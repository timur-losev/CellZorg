// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   under server/src/main/java/org/elasticsearch/:
//     action/admin/indices/stats/CommonStats.java (sections, add, toXContent order, getTotalMemory)
//     action/admin/indices/stats/CommonStatsFlags.java (Flag, ALL, SHARD_LEVEL, NONE, all, clear, set)
//     action/admin/indices/stats/ShardStats.java (toXContent)
//     index/shard/DocsStats.java, index/shard/ShardCountStats.java, index/store/StoreStats.java
//     index/shard/IndexingStats.java (and its Stats: write loads, the weighted-mean add)
//     index/get/GetStats.java, index/search/stats/SearchStats.java (Stats, groups)
//     index/merge/MergeStats.java, index/refresh/RefreshStats.java, index/flush/FlushStats.java
//     index/warmer/WarmerStats.java, index/cache/query/QueryCacheStats.java
//     index/fielddata/FieldDataStats.java (GlobalOrdinalsStats), common/FieldMemoryStats.java
//     search/suggest/completion/CompletionStats.java
//     index/engine/SegmentsStats.java (FileStats), index/store/LuceneFilesExtensions.java
//     index/translog/TranslogStats.java, index/cache/request/RequestCacheStats.java
//     index/recovery/RecoveryStats.java, index/bulk/stats/BulkStats.java
//     index/mapper/NodeMappingStats.java
//     index/shard/DenseVectorStats.java (AutoCalibrationEntry), index/shard/SparseVectorStats.java
//     index/codec/vectors/diskbbq/SegmentCalibrationParameters.java (Osq: equality, toXContent)
//     index/codec/vectors/diskbbq/QuantEncoding.java (bits, queryBits)
//     index/engine/CommitStats.java, index/seqno/SeqNoStats.java, index/seqno/RetentionLeaseStats.java
//     common/metrics/ExponentiallyWeightedMovingRate.java
//     common/util/Maps.java (newMapWithExpectedSize, capacity)
//     common/xcontent/XContentElasticsearchExtension.java (TimeValue/ByteSizeValue raw values)
//   libs/x-content/src/main/java/org/elasticsearch/xcontent/XContentBuilder.java (humanReadableField)
//
// The value classes of the index statistics (GET _stats, the shard-level
// stats of _nodes/stats): what each section holds, how two of them add up
// when shards are aggregated, and the JSON each writes. Nothing here
// collects a number from a shard.
//
// JVM artifacts: the Atomic* counters of RecoveryStats and the
// synchronization of ExponentiallyWeightedMovingRate guard concurrent
// updates; plain fields under &mut replace them. Transport serialization
// (writeTo / StreamInput constructors) is not ported: nothing here goes
// over the wire yet.
//
// Contract kept on purpose: the iteration order of the java.util.HashMap
// fields (search groups, fielddata / completion per-field sizes, global
// ordinals per field, segment file sizes) is what the JSON shows, so those
// maps are modelled with their table history (JavaHashMap below), not as
// insertion-ordered or sorted maps.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use core_codec_lucene::java_hash::JavaHashSet;
use core_codec_lucene::java_math::round_f64;
pub use es_codec::state_format::{RetentionLease, RetentionLeases};
use es_data::java_fmt::{java_double, java_float};
use es_data::json::string as json_string;

use crate::byte_size::{ByteSizeValue, Unit};
use crate::errors::EsException;
use crate::settings::human_readable_time;

// ------------------------------------------------------------- the builder

/// Compact JSON writer standing in for XContentBuilder over Jackson's JSON
/// generator (no whitespace). Commas are handled internally: every value
/// written inside an object or array after the first gets one. Doubles
/// are written as Double.toString writes them (NaN and the infinities as
/// strings, Jackson's WRITE_NAN_AS_STRINGS), strings with Jackson's
/// escaping. Nothing checks that names and values alternate properly; the
/// callers below always pair them.
#[derive(Debug, Clone, Default)]
pub struct XContentBuilder {
    out: String,
    human: bool,
    /// One entry per open object or array: whether it has a member yet.
    open: Vec<bool>,
    /// A field name was just written: the next value takes no comma.
    after_name: bool,
}

impl XContentBuilder {
    /// A builder; `human` is the `?human` flag (humanReadable(true)).
    pub fn new(human: bool) -> Self {
        Self { out: String::new(), human, open: Vec::new(), after_name: false }
    }

    /// XContentBuilder.humanReadable()
    pub fn human_readable(&self) -> bool {
        self.human
    }

    fn separate(&mut self) {
        if self.after_name {
            self.after_name = false;
            return;
        }
        if let Some(has_member) = self.open.last_mut() {
            if *has_member {
                self.out.push(',');
            }
            *has_member = true;
        }
    }

    /// field(name): the name; the next value call writes its value.
    pub fn field_name(&mut self, name: &str) -> &mut Self {
        self.separate();
        self.out.push_str(&json_string(name));
        self.out.push(':');
        self.after_name = true;
        self
    }

    /// startObject(name) with a name, startObject() without one (an
    /// array element, the root, or the value after `field_name`).
    /// builder.humanReadable()
    pub fn is_human(&self) -> bool {
        self.human
    }

    pub fn start_object(&mut self, name: Option<&str>) -> &mut Self {
        if let Some(name) = name {
            self.field_name(name);
        }
        self.separate();
        self.out.push('{');
        self.open.push(false);
        self
    }

    pub fn end_object(&mut self) -> &mut Self {
        self.out.push('}');
        self.open.pop();
        self
    }

    /// startArray(name)
    pub fn start_array(&mut self, name: &str) -> &mut Self {
        self.field_name(name);
        self.separate();
        self.out.push('[');
        self.open.push(false);
        self
    }

    pub fn end_array(&mut self) -> &mut Self {
        self.out.push(']');
        self.open.pop();
        self
    }

    pub fn value_i64(&mut self, value: i64) -> &mut Self {
        self.separate();
        self.out.push_str(&value.to_string());
        self
    }

    /// value(double): Double.toString; NaN and the infinities quoted.
    pub fn value_f64(&mut self, value: f64) -> &mut Self {
        self.separate();
        if value.is_finite() {
            self.out.push_str(&java_double(value));
        } else {
            self.out.push_str(&json_string(&java_double(value)));
        }
        self
    }

    /// value(float): Float.toString; NaN and the infinities quoted.
    pub fn value_f32(&mut self, value: f32) -> &mut Self {
        self.separate();
        if value.is_finite() {
            self.out.push_str(&java_float(value));
        } else {
            self.out.push_str(&json_string(&java_float(value)));
        }
        self
    }

    pub fn value_bool(&mut self, value: bool) -> &mut Self {
        self.separate();
        self.out.push_str(if value { "true" } else { "false" });
        self
    }

    pub fn value_str(&mut self, value: &str) -> &mut Self {
        self.separate();
        self.out.push_str(&json_string(value));
        self
    }

    pub fn value_null(&mut self) -> &mut Self {
        self.separate();
        self.out.push_str("null");
        self
    }

    /// A value already rendered as compact JSON, copied as is.
    pub fn value_raw(&mut self, json: &str) -> &mut Self {
        self.separate();
        self.out.push_str(json);
        self
    }

    pub fn field_i64(&mut self, name: &str, value: i64) -> &mut Self {
        self.field_name(name).value_i64(value)
    }

    pub fn field_f64(&mut self, name: &str, value: f64) -> &mut Self {
        self.field_name(name).value_f64(value)
    }

    pub fn field_f32(&mut self, name: &str, value: f32) -> &mut Self {
        self.field_name(name).value_f32(value)
    }

    pub fn field_bool(&mut self, name: &str, value: bool) -> &mut Self {
        self.field_name(name).value_bool(value)
    }

    pub fn field_str(&mut self, name: &str, value: &str) -> &mut Self {
        self.field_name(name).value_str(value)
    }

    /// field(name, (String) value): null when absent.
    pub fn field_opt_str(&mut self, name: &str, value: Option<&str>) -> &mut Self {
        match value {
            Some(v) => self.field_str(name, v),
            None => self.field_null(name),
        }
    }

    pub fn field_null(&mut self, name: &str) -> &mut Self {
        self.field_name(name).value_null()
    }

    pub fn field_raw(&mut self, name: &str, json: &str) -> &mut Self {
        self.field_name(name).value_raw(json)
    }

    /// humanReadableField(raw, readable, new TimeValue(millis)): with
    /// `?human` the TimeValue's toString first, then the milliseconds.
    pub fn human_readable_time_millis(&mut self, raw: &str, readable: &str, millis: i64) -> &mut Self {
        if self.human {
            self.field_str(readable, &human_readable_time(millis, 1_000_000));
        }
        self.field_i64(raw, millis)
    }

    /// humanReadableField(raw, readable, TimeValue.timeValueNanos(nanos)):
    /// the readable value from the nanoseconds, the raw one their
    /// milliseconds (TimeValue.millis(): truncated).
    pub fn human_readable_time_nanos(&mut self, raw: &str, readable: &str, nanos: i64) -> &mut Self {
        if self.human {
            self.field_str(readable, &human_readable_time(nanos, 1));
        }
        self.field_i64(raw, nanos / 1_000_000)
    }

    /// humanReadableField(raw, readable, ByteSizeValue.ofBytes(bytes)):
    /// with `?human` its toString ("5.6kb") first, then the bytes.
    pub fn human_readable_bytes(&mut self, raw: &str, readable: &str, bytes: i64) -> &mut Self {
        if self.human {
            self.field_str(readable, &byte_size_string(bytes));
        }
        self.field_i64(raw, bytes)
    }

    /// The JSON written so far.
    pub fn as_str(&self) -> &str {
        &self.out
    }

    pub fn into_string(self) -> String {
        self.out
    }
}

/// ByteSizeValue.ofBytes(bytes).toString()
fn byte_size_string(bytes: i64) -> String {
    ByteSizeValue { bytes, desired_unit: Unit::Bytes }.to_java_string()
}

/// The request parameters the toXContent methods read. `human` is the
/// builder's flag: build the XContentBuilder with `XContentBuilder::new(
/// params.human)`. `include_off_heap` is `include_off_heap` (DenseVector:
/// the off_heap block; IndicesStatsResponse defaults it to true for the
/// `_all` and per-index sections when the request does not give it),
/// `include_per_field_stats` the per-field off-heap sizes (the per-index
/// primaries/total sections set it to true), `include_auto_calibration`
/// the calibration entries inside them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StatsParams {
    pub human: bool,
    pub include_off_heap: bool,
    pub include_per_field_stats: bool,
    pub include_auto_calibration: bool,
}

// ------------------------------------------------------- java.util.HashMap

/// A java.util.HashMap<String, V> as far as the JSON shows it: its entries
/// and the order it iterates them in, which depends on the table's
/// capacity and on how each key went in (put appends to its bucket,
/// merge prepends; a table grows when the size passes 3/4 of it). Build
/// it with the same calls Elasticsearch makes and `iter` yields Java's
/// order. Equality is Map.equals: same keys and values, order ignored.
#[derive(Debug, Clone)]
pub struct JavaHashMap<V> {
    order: JavaHashSet,
    values: BTreeMap<String, V>,
}

impl<V> Default for JavaHashMap<V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<V: PartialEq> PartialEq for JavaHashMap<V> {
    fn eq(&self, other: &Self) -> bool {
        self.values == other.values
    }
}

impl<V> JavaHashMap<V> {
    /// `new HashMap<>()`
    pub fn new() -> Self {
        Self { order: JavaHashSet::new(), values: BTreeMap::new() }
    }

    /// `new HashMap<>(initialCapacity)`
    pub fn with_capacity(initial_capacity: usize) -> Self {
        Self { order: JavaHashSet::with_capacity(initial_capacity), values: BTreeMap::new() }
    }

    /// Maps.newMapWithExpectedSize(expectedSize) (also how StreamInput
    /// reads a map off the wire): `new HashMap<>(capacity(expectedSize))`.
    pub fn with_expected_size(expected_size: usize) -> Self {
        let capacity =
            if expected_size < 2 { expected_size + 1 } else { (expected_size as f64 / 0.75 + 1.0) as usize };
        Self::with_capacity(capacity)
    }

    /// `new HashMap<>()` and a put for each entry, in order.
    pub fn from_puts(entries: impl IntoIterator<Item = (String, V)>) -> Self {
        let mut map = Self::new();
        for (k, v) in entries {
            map.put(&k, v);
        }
        map
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.values.contains_key(key)
    }

    pub fn get(&self, key: &str) -> Option<&V> {
        self.values.get(key)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut V> {
        self.values.get_mut(key)
    }

    /// HashMap.put: a new key goes to the tail of its bucket; a present
    /// one keeps its place.
    pub fn put(&mut self, key: &str, value: V) {
        self.order.insert(key);
        self.values.insert(key.to_string(), value);
    }

    /// HashMap.putIfAbsent
    pub fn put_if_absent(&mut self, key: &str, value: V) {
        if !self.values.contains_key(key) {
            self.put(key, value);
        }
    }

    /// HashMap.merge(key, value, remap): a new key goes to the head of its
    /// bucket (the table may grow first, even for a present key).
    pub fn merge(&mut self, key: &str, value: V, remap: impl FnOnce(V, V) -> V) {
        self.order.compute_if_absent(key);
        let merged = match self.values.remove(key) {
            Some(old) => remap(old, value),
            None => value,
        };
        self.values.insert(key.to_string(), merged);
    }

    /// HashMap.clear: the table keeps its size.
    pub fn clear(&mut self) {
        let keys: Vec<String> = self.order.iter().map(str::to_string).collect();
        for k in keys {
            self.order.remove(&k);
        }
        self.values.clear();
    }

    /// The entries in Java's iteration order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &V)> + '_ {
        self.order.iter().map(move |k| (k, &self.values[k]))
    }

    /// The keys in Java's iteration order.
    pub fn keys(&self) -> impl Iterator<Item = &str> + '_ {
        self.order.iter()
    }
}

impl<V: Clone> JavaHashMap<V> {
    /// `new HashMap<>(this)`: pre-sized for this map's size, filled in its
    /// iteration order.
    pub fn copy(&self) -> Self {
        Self { order: self.order.copy_of_map(), values: self.values.clone() }
    }
}

/// String.compareTo order (UTF-16 code units), as `stream().sorted()`.
fn java_sorted<'a>(keys: impl Iterator<Item = &'a String>) -> Vec<&'a String> {
    let mut keys: Vec<&String> = keys.collect();
    keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    keys
}

// ------------------------------------------------------------------- flags

/// CommonStatsFlags.Flag, in declaration order (the order EnumSet
/// iterates them).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Flag {
    Store,
    Indexing,
    Get,
    Search,
    Merge,
    Flush,
    Refresh,
    QueryCache,
    FieldData,
    Docs,
    Warmer,
    Completion,
    Segments,
    Translog,
    RequestCache,
    Recovery,
    Bulk,
    Shards,
    Mappings,
    DenseVector,
    SparseVector,
}

impl Flag {
    /// Flag.values()
    pub const ALL: [Flag; 21] = [
        Flag::Store,
        Flag::Indexing,
        Flag::Get,
        Flag::Search,
        Flag::Merge,
        Flag::Flush,
        Flag::Refresh,
        Flag::QueryCache,
        Flag::FieldData,
        Flag::Docs,
        Flag::Warmer,
        Flag::Completion,
        Flag::Segments,
        Flag::Translog,
        Flag::RequestCache,
        Flag::Recovery,
        Flag::Bulk,
        Flag::Shards,
        Flag::Mappings,
        Flag::DenseVector,
        Flag::SparseVector,
    ];

    /// getRestName()
    pub fn rest_name(self) -> &'static str {
        match self {
            Flag::Store => "store",
            Flag::Indexing => "indexing",
            Flag::Get => "get",
            Flag::Search => "search",
            Flag::Merge => "merge",
            Flag::Flush => "flush",
            Flag::Refresh => "refresh",
            Flag::QueryCache => "query_cache",
            Flag::FieldData => "fielddata",
            Flag::Docs => "docs",
            Flag::Warmer => "warmer",
            Flag::Completion => "completion",
            Flag::Segments => "segments",
            Flag::Translog => "translog",
            Flag::RequestCache => "request_cache",
            Flag::Recovery => "recovery",
            Flag::Bulk => "bulk",
            Flag::Shards => "shard_stats",
            Flag::Mappings => "mappings",
            Flag::DenseVector => "dense_vector",
            Flag::SparseVector => "sparse_vector",
        }
    }

    /// getIndex(): the bit in the wire form (14 was Suggest, unused).
    pub fn index(self) -> u32 {
        match self {
            Flag::Store => 0,
            Flag::Indexing => 1,
            Flag::Get => 2,
            Flag::Search => 3,
            Flag::Merge => 4,
            Flag::Flush => 5,
            Flag::Refresh => 6,
            Flag::QueryCache => 7,
            Flag::FieldData => 8,
            Flag::Docs => 9,
            Flag::Warmer => 10,
            Flag::Completion => 11,
            Flag::Segments => 12,
            Flag::Translog => 13,
            Flag::RequestCache => 15,
            Flag::Recovery => 16,
            Flag::Bulk => 17,
            Flag::Shards => 18,
            Flag::Mappings => 19,
            Flag::DenseVector => 20,
            Flag::SparseVector => 21,
        }
    }

    /// The flag whose rest name this is.
    pub fn from_rest_name(name: &str) -> Option<Flag> {
        Flag::ALL.into_iter().find(|f| f.rest_name() == name)
    }
}

/// CommonStatsFlags. Java's null arrays are empty vectors here: every
/// reader of groups / fieldDataFields / completionDataFields tests them
/// with CollectionUtils.isEmpty, which treats null and empty alike.
/// `Default` is `new CommonStatsFlags()`: every flag set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommonStatsFlags {
    pub flags: BTreeSet<Flag>,
    pub groups: Vec<String>,
    pub field_data_fields: Vec<String>,
    pub completion_data_fields: Vec<String>,
    pub include_segment_file_sizes: bool,
    pub include_unloaded_segments: bool,
}

impl Default for CommonStatsFlags {
    fn default() -> Self {
        Self::all()
    }
}

impl CommonStatsFlags {
    /// CommonStatsFlags.ALL / new CommonStatsFlags().all()
    pub fn all() -> Self {
        Self {
            flags: Flag::ALL.into_iter().collect(),
            groups: Vec::new(),
            field_data_fields: Vec::new(),
            completion_data_fields: Vec::new(),
            include_segment_file_sizes: false,
            include_unloaded_segments: false,
        }
    }

    /// CommonStatsFlags.NONE / new CommonStatsFlags().clear()
    pub fn none() -> Self {
        Self { flags: BTreeSet::new(), ..Self::all() }
    }

    /// CommonStatsFlags.SHARD_LEVEL: all but Mappings.
    pub fn shard_level() -> Self {
        let mut flags = Self::all();
        flags.set(Flag::Mappings, false);
        flags
    }

    /// new CommonStatsFlags(Flag... flags): the given flags, or all of
    /// them when none is given.
    pub fn from_flags(flags: &[Flag]) -> Self {
        if flags.is_empty() {
            Self::all()
        } else {
            Self { flags: flags.iter().copied().collect(), ..Self::none() }
        }
    }

    /// all(): every flag, and the other options back to their defaults.
    pub fn set_all(&mut self) -> &mut Self {
        *self = Self::all();
        self
    }

    /// clear(): no flag, and the other options back to their defaults.
    pub fn clear(&mut self) -> &mut Self {
        *self = Self::none();
        self
    }

    pub fn any_set(&self) -> bool {
        !self.flags.is_empty()
    }

    /// getFlags(): the set flags in declaration order.
    pub fn get_flags(&self) -> Vec<Flag> {
        self.flags.iter().copied().collect()
    }

    pub fn is_set(&self, flag: Flag) -> bool {
        self.flags.contains(&flag)
    }

    pub fn set(&mut self, flag: Flag, add: bool) -> &mut Self {
        if add {
            self.flags.insert(flag);
        } else {
            self.flags.remove(&flag);
        }
        self
    }

    /// The flags CommonStats.getShardLevelStats keeps: these ones, less
    /// those SHARD_LEVEL does not have (Mappings).
    pub fn filtered_to_shard_level(&self) -> Self {
        let shard_level = Self::shard_level();
        let mut filtered = self.clone();
        for flag in self.get_flags() {
            filtered.set(flag, shard_level.is_set(flag));
        }
        filtered
    }
}

// ------------------------------------------------------------ the sections

/// DocsStats
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DocsStats {
    pub count: i64,
    pub deleted: i64,
    /// -1 when unknown; add keeps the known side.
    pub total_size_in_bytes: i64,
}

impl DocsStats {
    pub fn add(&mut self, other: &DocsStats) {
        if self.total_size_in_bytes == -1 {
            self.total_size_in_bytes = other.total_size_in_bytes;
        } else if other.total_size_in_bytes != -1 {
            self.total_size_in_bytes += other.total_size_in_bytes;
        }
        self.count += other.count;
        self.deleted += other.deleted;
    }

    pub fn to_xcontent(&self, b: &mut XContentBuilder, _params: &StatsParams) {
        b.start_object(Some("docs"));
        b.field_i64("count", self.count);
        b.field_i64("deleted", self.deleted);
        b.human_readable_bytes("total_size_in_bytes", "total_size", self.total_size_in_bytes);
        b.end_object();
    }
}

/// ShardCountStats
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShardCountStats {
    pub total_count: i64,
}

impl ShardCountStats {
    /// add(other) (Java returns a new instance; this adds in place).
    pub fn add(&mut self, other: &ShardCountStats) {
        self.total_count += other.total_count;
    }

    pub fn to_xcontent(&self, b: &mut XContentBuilder, _params: &StatsParams) {
        b.start_object(Some("shard_stats"));
        b.field_i64("total_count", self.total_count);
        b.end_object();
    }
}

/// StoreStats
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StoreStats {
    pub size_in_bytes: i64,
    pub total_data_set_size_in_bytes: i64,
    /// A prediction of how much larger the store will grow, or
    /// UNKNOWN_RESERVED_BYTES.
    pub reserved_size_in_bytes: i64,
}

impl StoreStats {
    pub const UNKNOWN_RESERVED_BYTES: i64 = -1;

    pub fn add(&mut self, other: &StoreStats) {
        let ignore_if_unknown = |r: i64| if r == Self::UNKNOWN_RESERVED_BYTES { 0 } else { r };
        self.size_in_bytes += other.size_in_bytes;
        self.total_data_set_size_in_bytes += other.total_data_set_size_in_bytes;
        self.reserved_size_in_bytes =
            ignore_if_unknown(self.reserved_size_in_bytes) + ignore_if_unknown(other.reserved_size_in_bytes);
    }

    pub fn to_xcontent(&self, b: &mut XContentBuilder, _params: &StatsParams) {
        b.start_object(Some("store"));
        b.human_readable_bytes("size_in_bytes", "size", self.size_in_bytes);
        b.human_readable_bytes("total_data_set_size_in_bytes", "total_data_set_size", self.total_data_set_size_in_bytes);
        b.human_readable_bytes("reserved_in_bytes", "reserved", self.reserved_size_in_bytes);
        b.end_object();
    }
}

/// IndexingStats.Stats
#[derive(Debug, Clone, Default, PartialEq)]
pub struct IndexingStatsTotals {
    pub index_count: i64,
    pub index_time_in_millis: i64,
    pub index_current: i64,
    pub index_failed_count: i64,
    pub index_failed_due_to_version_conflict_count: i64,
    pub delete_count: i64,
    pub delete_time_in_millis: i64,
    pub delete_current: i64,
    pub noop_update_count: i64,
    pub throttle_time_in_millis: i64,
    pub is_throttled: bool,
    pub total_indexing_time_since_shard_started_in_nanos: i64,
    /// The indexing time plus the time spent writing indexing buffers on
    /// the indexing threads: the numerator of write_load.
    pub total_indexing_execution_time_since_shard_started_in_nanos: i64,
    pub total_active_time_in_nanos: i64,
    /// recent_write_load as stored (an EWMR rate for one shard, the
    /// active-time-weighted mean of those once added up).
    pub recent_indexing_load: f64,
    /// peak_write_load as stored.
    pub peak_indexing_load: f64,
}

impl IndexingStatsTotals {
    pub fn add(&mut self, stats: &IndexingStatsTotals) {
        self.index_count += stats.index_count;
        self.index_time_in_millis += stats.index_time_in_millis;
        self.index_current += stats.index_current;
        self.index_failed_count += stats.index_failed_count;
        self.index_failed_due_to_version_conflict_count += stats.index_failed_due_to_version_conflict_count;
        self.delete_count += stats.delete_count;
        self.delete_time_in_millis += stats.delete_time_in_millis;
        self.delete_current += stats.delete_current;
        self.noop_update_count += stats.noop_update_count;
        self.throttle_time_in_millis += stats.throttle_time_in_millis;
        if self.is_throttled != stats.is_throttled {
            // when combining, one throttled side makes the result throttled
            self.is_throttled = true;
        }
        self.total_indexing_time_since_shard_started_in_nanos += stats.total_indexing_time_since_shard_started_in_nanos;
        self.total_indexing_execution_time_since_shard_started_in_nanos +=
            stats.total_indexing_execution_time_since_shard_started_in_nanos;
        self.total_active_time_in_nanos += stats.total_active_time_in_nanos;
        // the updating formula of a mean weighted by active time, evaluated
        // as Java does: ((x - mean) * (double) w) / (double) total
        if self.total_active_time_in_nanos > 0 {
            let weight = stats.total_active_time_in_nanos as f64;
            let total = self.total_active_time_in_nanos as f64;
            self.recent_indexing_load += (stats.recent_indexing_load - self.recent_indexing_load) * weight / total;
            self.peak_indexing_load += (stats.peak_indexing_load - self.peak_indexing_load) * weight / total;
        }
    }

    /// getWriteLoad(): computed when rendered, the ratio of the summed
    /// execution time to the summed active time.
    pub fn write_load(&self) -> f64 {
        if self.total_active_time_in_nanos > 0 {
            self.total_indexing_execution_time_since_shard_started_in_nanos as f64 / self.total_active_time_in_nanos as f64
        } else {
            0.0
        }
    }

    /// getRecentWriteLoad()
    pub fn recent_write_load(&self) -> f64 {
        self.recent_indexing_load
    }

    /// getPeakWriteLoad()
    pub fn peak_write_load(&self) -> f64 {
        self.peak_indexing_load
    }

    /// getTotalActiveTimeInMillis()
    pub fn total_active_time_in_millis(&self) -> i64 {
        self.total_active_time_in_nanos / 1_000_000
    }

    /// getTotalIndexingExecutionTimeInMillis()
    pub fn total_indexing_execution_time_in_millis(&self) -> i64 {
        self.total_indexing_execution_time_since_shard_started_in_nanos / 1_000_000
    }

    /// The fields, without an enclosing object.
    pub fn to_xcontent(&self, b: &mut XContentBuilder, _params: &StatsParams) {
        b.field_i64("index_total", self.index_count);
        b.human_readable_time_millis("index_time_in_millis", "index_time", self.index_time_in_millis);
        b.field_i64("index_current", self.index_current);
        b.field_i64("index_failed", self.index_failed_count);
        b.field_i64("index_failed_due_to_version_conflict", self.index_failed_due_to_version_conflict_count);
        b.field_i64("delete_total", self.delete_count);
        b.human_readable_time_millis("delete_time_in_millis", "delete_time", self.delete_time_in_millis);
        b.field_i64("delete_current", self.delete_current);
        b.field_i64("noop_update_total", self.noop_update_count);
        b.field_bool("is_throttled", self.is_throttled);
        b.human_readable_time_millis("throttle_time_in_millis", "throttle_time", self.throttle_time_in_millis);
        b.field_f64("write_load", self.write_load());
        b.field_f64("recent_write_load", self.recent_write_load());
        b.field_f64("peak_write_load", self.peak_write_load());
    }
}

/// IndexingStats
#[derive(Debug, Clone, Default, PartialEq)]
pub struct IndexingStats {
    /// totalStats
    pub total: IndexingStatsTotals,
}

impl IndexingStats {
    pub fn add(&mut self, other: &IndexingStats) {
        self.add_totals(other);
    }

    pub fn add_totals(&mut self, other: &IndexingStats) {
        self.total.add(&other.total);
    }

    pub fn to_xcontent(&self, b: &mut XContentBuilder, params: &StatsParams) {
        b.start_object(Some("indexing"));
        self.total.to_xcontent(b, params);
        b.end_object();
    }
}

/// GetStats
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GetStats {
    pub exists_count: i64,
    pub exists_time_in_millis: i64,
    pub missing_count: i64,
    pub missing_time_in_millis: i64,
    pub current: i64,
}

impl GetStats {
    /// add: `current` is added here and again by addTotals, so an
    /// aggregate counts each shard's in-flight gets twice (as ES does).
    pub fn add(&mut self, stats: &GetStats) {
        self.current += stats.current;
        self.add_totals(stats);
    }

    pub fn add_totals(&mut self, stats: &GetStats) {
        self.exists_count += stats.exists_count;
        self.exists_time_in_millis += stats.exists_time_in_millis;
        self.missing_count += stats.missing_count;
        self.missing_time_in_millis += stats.missing_time_in_millis;
        self.current += stats.current;
    }

    /// getCount()
    pub fn count(&self) -> i64 {
        self.exists_count + self.missing_count
    }

    /// getTimeInMillis()
    pub fn time_in_millis(&self) -> i64 {
        self.exists_time_in_millis + self.missing_time_in_millis
    }

    pub fn to_xcontent(&self, b: &mut XContentBuilder, _params: &StatsParams) {
        b.start_object(Some("get"));
        b.field_i64("total", self.count());
        // the readable name is "getTime" (Fields.TIME), not "time"
        b.human_readable_time_millis("time_in_millis", "getTime", self.time_in_millis());
        b.field_i64("exists_total", self.exists_count);
        b.human_readable_time_millis("exists_time_in_millis", "exists_time", self.exists_time_in_millis);
        b.field_i64("missing_total", self.missing_count);
        b.human_readable_time_millis("missing_time_in_millis", "missing_time", self.missing_time_in_millis);
        b.field_i64("current", self.current);
        b.end_object();
    }
}

/// SearchStats.Stats
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SearchStatsTotals {
    pub query_count: i64,
    pub query_time_in_millis: i64,
    pub query_current: i64,
    pub fetch_count: i64,
    pub fetch_time_in_millis: i64,
    pub fetch_current: i64,
    pub scroll_count: i64,
    pub scroll_time_in_millis: i64,
    pub scroll_current: i64,
    pub suggest_count: i64,
    pub suggest_time_in_millis: i64,
    pub suggest_current: i64,
    pub query_failure: i64,
    pub fetch_failure: i64,
    /// recent_search_load: summed (not averaged) when added.
    pub recent_search_load: f64,
}

impl SearchStatsTotals {
    pub fn add(&mut self, stats: &SearchStatsTotals) {
        self.query_count += stats.query_count;
        self.query_time_in_millis += stats.query_time_in_millis;
        self.query_current += stats.query_current;
        self.query_failure += stats.query_failure;
        self.fetch_count += stats.fetch_count;
        self.fetch_time_in_millis += stats.fetch_time_in_millis;
        self.fetch_current += stats.fetch_current;
        self.fetch_failure += stats.fetch_failure;
        self.scroll_count += stats.scroll_count;
        self.scroll_time_in_millis += stats.scroll_time_in_millis;
        self.scroll_current += stats.scroll_current;
        self.suggest_count += stats.suggest_count;
        self.suggest_time_in_millis += stats.suggest_time_in_millis;
        self.suggest_current += stats.suggest_current;
        self.recent_search_load += stats.recent_search_load;
    }

    /// addForClosingShard: the totals of a shard being closed, its open
    /// scrolls counted as finished ones, no current counts.
    pub fn add_for_closing_shard(&mut self, stats: &SearchStatsTotals) {
        self.query_count += stats.query_count;
        self.query_time_in_millis += stats.query_time_in_millis;
        self.query_failure += stats.query_failure;
        self.fetch_count += stats.fetch_count;
        self.fetch_time_in_millis += stats.fetch_time_in_millis;
        self.fetch_failure += stats.fetch_failure;
        self.scroll_count += stats.scroll_count;
        self.scroll_time_in_millis += stats.scroll_time_in_millis;
        self.scroll_count += stats.scroll_current;
        self.suggest_count += stats.suggest_count;
        self.suggest_time_in_millis += stats.suggest_time_in_millis;
        self.recent_search_load += stats.recent_search_load;
    }

    /// The fields, without an enclosing object.
    pub fn to_xcontent(&self, b: &mut XContentBuilder, _params: &StatsParams) {
        b.field_i64("query_total", self.query_count);
        b.human_readable_time_millis("query_time_in_millis", "query_time", self.query_time_in_millis);
        b.field_i64("query_current", self.query_current);
        b.field_i64("query_failure", self.query_failure);
        b.field_i64("fetch_total", self.fetch_count);
        b.human_readable_time_millis("fetch_time_in_millis", "fetch_time", self.fetch_time_in_millis);
        b.field_i64("fetch_current", self.fetch_current);
        b.field_i64("fetch_failure", self.fetch_failure);
        b.field_i64("scroll_total", self.scroll_count);
        b.human_readable_time_millis("scroll_time_in_millis", "scroll_time", self.scroll_time_in_millis);
        b.field_i64("scroll_current", self.scroll_current);
        b.field_i64("suggest_total", self.suggest_count);
        b.human_readable_time_millis("suggest_time_in_millis", "suggest_time", self.suggest_time_in_millis);
        b.field_i64("suggest_current", self.suggest_current);
        b.field_f64("recent_search_load", self.recent_search_load);
    }
}

/// SearchStats
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SearchStats {
    /// totalStats
    pub total: SearchStatsTotals,
    pub open_contexts: i64,
    /// groupStats: a HashMap. A shard builds it as ShardSearchStats.stats
    /// does: `with_expected_size(<all groups the shard knows>)`, then a
    /// put for each requested group in the order the shard's own group
    /// map iterates.
    pub group_stats: Option<JavaHashMap<SearchStatsTotals>>,
}

impl SearchStats {
    pub fn add(&mut self, other: &SearchStats) {
        self.add_totals(other);
        self.open_contexts += other.open_contexts;
        if let Some(theirs) = other.group_stats.as_ref().filter(|g| !g.is_empty()) {
            let mine = self.group_stats.get_or_insert_with(|| JavaHashMap::with_expected_size(theirs.len()));
            for (key, value) in theirs.iter() {
                mine.put_if_absent(key, SearchStatsTotals::default());
                mine.get_mut(key).expect("present").add(value);
            }
        }
    }

    pub fn add_totals(&mut self, other: &SearchStats) {
        self.total.add(&other.total);
    }

    pub fn add_totals_for_closing_shard(&mut self, other: &SearchStats) {
        self.total.add_for_closing_shard(&other.total);
    }

    pub fn to_xcontent(&self, b: &mut XContentBuilder, params: &StatsParams) {
        b.start_object(Some("search"));
        b.field_i64("open_contexts", self.open_contexts);
        self.total.to_xcontent(b, params);
        if let Some(groups) = self.group_stats.as_ref().filter(|g| !g.is_empty()) {
            b.start_object(Some("groups"));
            for (key, value) in groups.iter() {
                b.start_object(Some(key));
                value.to_xcontent(b, params);
                b.end_object();
            }
            b.end_object();
        }
        b.end_object();
    }
}

/// MergeStats
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MergeStats {
    pub total: i64,
    pub total_time_in_millis: i64,
    pub total_num_docs: i64,
    pub total_size_in_bytes: i64,
    pub current: i64,
    pub current_num_docs: i64,
    pub current_size_in_bytes: i64,
    pub total_stopped_time_in_millis: i64,
    pub total_throttled_time_in_millis: i64,
    /// Long.MAX_VALUE (unthrottled) absorbs any sum.
    pub total_bytes_per_sec_auto_throttle: i64,
}

impl MergeStats {
    /// add(long totalMerges, ..., double mbPerSecAutoThrottle): one
    /// shard's merge counters (the auto-throttle rate in MB/s, made bytes
    /// by `(long) (mb * 1024 * 1024)`).
    #[allow(clippy::too_many_arguments)]
    pub fn add_merges(
        &mut self,
        total_merges: i64,
        total_merge_time: i64,
        total_num_docs: i64,
        total_size_in_bytes: i64,
        current_merges: i64,
        current_num_docs: i64,
        current_size_in_bytes: i64,
        stopped_time_millis: i64,
        throttled_time_millis: i64,
        mb_per_sec_auto_throttle: f64,
    ) {
        self.total += total_merges;
        self.total_time_in_millis += total_merge_time;
        self.total_num_docs += total_num_docs;
        self.total_size_in_bytes += total_size_in_bytes;
        self.current += current_merges;
        self.current_num_docs += current_num_docs;
        self.current_size_in_bytes += current_size_in_bytes;
        self.total_stopped_time_in_millis += stopped_time_millis;
        self.total_throttled_time_in_millis += throttled_time_millis;
        // (long) of a double saturates, NaN gives 0: as `as i64`
        let bytes_per_sec_auto_throttle = (mb_per_sec_auto_throttle * 1024.0 * 1024.0) as i64;
        self.add_auto_throttle(bytes_per_sec_auto_throttle);
    }

    fn add_auto_throttle(&mut self, bytes_per_sec: i64) {
        if self.total_bytes_per_sec_auto_throttle == i64::MAX || bytes_per_sec == i64::MAX {
            self.total_bytes_per_sec_auto_throttle = i64::MAX;
        } else {
            self.total_bytes_per_sec_auto_throttle += bytes_per_sec;
        }
    }

    pub fn add(&mut self, other: &MergeStats) {
        self.current += other.current;
        self.current_num_docs += other.current_num_docs;
        self.current_size_in_bytes += other.current_size_in_bytes;
        self.add_totals(other);
    }

    pub fn add_totals(&mut self, other: &MergeStats) {
        self.total += other.total;
        self.total_time_in_millis += other.total_time_in_millis;
        self.total_num_docs += other.total_num_docs;
        self.total_size_in_bytes += other.total_size_in_bytes;
        self.total_stopped_time_in_millis += other.total_stopped_time_in_millis;
        self.total_throttled_time_in_millis += other.total_throttled_time_in_millis;
        self.add_auto_throttle(other.total_bytes_per_sec_auto_throttle);
    }

    pub fn to_xcontent(&self, b: &mut XContentBuilder, _params: &StatsParams) {
        b.start_object(Some("merges"));
        b.field_i64("current", self.current);
        b.field_i64("current_docs", self.current_num_docs);
        b.human_readable_bytes("current_size_in_bytes", "current_size", self.current_size_in_bytes);
        b.field_i64("total", self.total);
        b.human_readable_time_millis("total_time_in_millis", "total_time", self.total_time_in_millis);
        b.field_i64("total_docs", self.total_num_docs);
        b.human_readable_bytes("total_size_in_bytes", "total_size", self.total_size_in_bytes);
        b.human_readable_time_millis(
            "total_stopped_time_in_millis",
            "total_stopped_time",
            self.total_stopped_time_in_millis,
        );
        b.human_readable_time_millis(
            "total_throttled_time_in_millis",
            "total_throttled_time",
            self.total_throttled_time_in_millis,
        );
        if b.human_readable() && self.total_bytes_per_sec_auto_throttle != -1 {
            b.field_str("total_auto_throttle", &byte_size_string(self.total_bytes_per_sec_auto_throttle));
        }
        b.field_i64("total_auto_throttle_in_bytes", self.total_bytes_per_sec_auto_throttle);
        b.end_object();
    }
}

/// RefreshStats
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RefreshStats {
    pub total: i64,
    pub total_time_in_millis: i64,
    pub external_total: i64,
    pub external_total_time_in_millis: i64,
    /// The number of waiting refresh listeners.
    pub listeners: i32,
}

impl RefreshStats {
    pub fn add(&mut self, other: &RefreshStats) {
        self.add_totals(other);
    }

    pub fn add_totals(&mut self, other: &RefreshStats) {
        self.total += other.total;
        self.total_time_in_millis += other.total_time_in_millis;
        self.external_total += other.external_total;
        self.external_total_time_in_millis += other.external_total_time_in_millis;
        self.listeners = self.listeners.wrapping_add(other.listeners);
    }

    pub fn to_xcontent(&self, b: &mut XContentBuilder, _params: &StatsParams) {
        b.start_object(Some("refresh"));
        b.field_i64("total", self.total);
        b.human_readable_time_millis("total_time_in_millis", "total_time", self.total_time_in_millis);
        b.field_i64("external_total", self.external_total);
        b.human_readable_time_millis(
            "external_total_time_in_millis",
            "external_total_time",
            self.external_total_time_in_millis,
        );
        b.field_i64("listeners", self.listeners as i64);
        b.end_object();
    }
}

/// FlushStats
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FlushStats {
    pub total: i64,
    pub periodic: i64,
    pub total_time_in_millis: i64,
    pub total_time_excluding_waiting_on_lock_in_millis: i64,
}

impl FlushStats {
    /// add(long total, long periodic, long totalTimeInMillis, long
    /// totalTimeWithoutWaitingInMillis)
    pub fn add_flushes(
        &mut self,
        total: i64,
        periodic: i64,
        total_time_in_millis: i64,
        total_time_without_waiting_in_millis: i64,
    ) {
        self.total += total;
        self.periodic += periodic;
        self.total_time_in_millis += total_time_in_millis;
        self.total_time_excluding_waiting_on_lock_in_millis += total_time_without_waiting_in_millis;
    }

    pub fn add(&mut self, other: &FlushStats) {
        self.add_totals(other);
    }

    pub fn add_totals(&mut self, other: &FlushStats) {
        self.total += other.total;
        self.periodic += other.periodic;
        self.total_time_in_millis += other.total_time_in_millis;
        self.total_time_excluding_waiting_on_lock_in_millis += other.total_time_excluding_waiting_on_lock_in_millis;
    }

    pub fn to_xcontent(&self, b: &mut XContentBuilder, _params: &StatsParams) {
        b.start_object(Some("flush"));
        b.field_i64("total", self.total);
        b.field_i64("periodic", self.periodic);
        b.human_readable_time_millis("total_time_in_millis", "total_time", self.total_time_in_millis);
        b.human_readable_time_millis(
            "total_time_excluding_waiting_on_lock_in_millis",
            "total_time_excluding_waiting",
            self.total_time_excluding_waiting_on_lock_in_millis,
        );
        b.end_object();
    }
}

/// WarmerStats
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WarmerStats {
    pub current: i64,
    pub total: i64,
    pub total_time_in_millis: i64,
}

impl WarmerStats {
    /// add(long current, long total, long totalTimeInMillis)
    pub fn add_warmings(&mut self, current: i64, total: i64, total_time_in_millis: i64) {
        self.current += current;
        self.total += total;
        self.total_time_in_millis += total_time_in_millis;
    }

    pub fn add(&mut self, other: &WarmerStats) {
        self.current += other.current;
        self.total += other.total;
        self.total_time_in_millis += other.total_time_in_millis;
    }

    pub fn to_xcontent(&self, b: &mut XContentBuilder, _params: &StatsParams) {
        b.start_object(Some("warmer"));
        b.field_i64("current", self.current);
        b.field_i64("total", self.total);
        b.human_readable_time_millis("total_time_in_millis", "total_time", self.total_time_in_millis);
        b.end_object();
    }
}

/// QueryCacheStats
#[derive(Debug, Clone, Default, PartialEq)]
pub struct QueryCacheStats {
    pub ram_bytes_used: i64,
    pub hit_count: i64,
    pub miss_count: i64,
    pub cache_count: i64,
    pub cache_size: i64,
}

impl QueryCacheStats {
    pub fn add(&mut self, other: &QueryCacheStats) {
        self.ram_bytes_used += other.ram_bytes_used;
        self.hit_count += other.hit_count;
        self.miss_count += other.miss_count;
        self.cache_count += other.cache_count;
        self.cache_size += other.cache_size;
    }

    /// addRamBytesUsed
    pub fn add_ram_bytes_used(&mut self, additional_ram_bytes_used: i64) {
        self.ram_bytes_used += additional_ram_bytes_used;
    }

    /// getTotalCount()
    pub fn total_count(&self) -> i64 {
        self.hit_count + self.miss_count
    }

    /// getEvictions(): computed, cacheCount - cacheSize.
    pub fn evictions(&self) -> i64 {
        self.cache_count - self.cache_size
    }

    pub fn to_xcontent(&self, b: &mut XContentBuilder, _params: &StatsParams) {
        b.start_object(Some("query_cache"));
        b.human_readable_bytes("memory_size_in_bytes", "memory_size", self.ram_bytes_used);
        b.field_i64("total_count", self.total_count());
        b.field_i64("hit_count", self.hit_count);
        b.field_i64("miss_count", self.miss_count);
        b.field_i64("cache_size", self.cache_size);
        b.field_i64("cache_count", self.cache_count);
        b.field_i64("evictions", self.evictions());
        b.end_object();
    }
}

/// FieldMemoryStats: memory per field, in a HashMap. A shard builds it
/// with `JavaHashMap::new()` and a put per field (ShardFieldData), or
/// `with_capacity(<number of patterns>)` and a merge per field
/// (CompletionStatsCache).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FieldMemoryStats {
    pub stats: JavaHashMap<i64>,
}

impl FieldMemoryStats {
    /// add: merged field by field (Long::sum).
    pub fn add(&mut self, other: &FieldMemoryStats) {
        for (field, value) in other.stats.iter() {
            self.stats.merge(field, *value, i64::wrapping_add);
        }
    }

    /// copy(): `new HashMap<>(stats)`
    pub fn copy(&self) -> Self {
        Self { stats: self.stats.copy() }
    }

    /// get(field): 0 when absent.
    pub fn get(&self, field: &str) -> i64 {
        self.stats.get(field).copied().unwrap_or(0)
    }

    pub fn contains_field(&self, field: &str) -> bool {
        self.stats.contains_key(field)
    }

    /// toXContent(builder, key, rawKey, readableKey)
    pub fn to_xcontent(&self, b: &mut XContentBuilder, key: &str, raw_key: &str, readable_key: &str) {
        b.start_object(Some(key));
        for (field, value) in self.stats.iter() {
            b.start_object(Some(field));
            b.human_readable_bytes(raw_key, readable_key, *value);
            b.end_object();
        }
        b.end_object();
    }
}

/// FieldDataStats.GlobalOrdinalsStats.GlobalOrdinalFieldStats
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FieldDataStatsGlobalOrdinalFieldStats {
    pub total_building_time: i64,
    pub value_count: i64,
}

/// GlobalOrdinalsStats' per-field map (a HashMap: a shard fills it with
/// `JavaHashMap::new()` and puts), shared the way Java shares it: `add`
/// adopts the other side's map by reference when this side has none, so
/// the merges later made into the adopting stats also change the stats it
/// was taken from. A shard listed after the totals of a response were
/// built shows them: the first shard's map, adopted by the totals, holds
/// every shard's fields with the largest value counts. Equality compares
/// the contents.
#[derive(Debug, Clone)]
pub struct SharedFieldOrdinalStats(Arc<Mutex<JavaHashMap<FieldDataStatsGlobalOrdinalFieldStats>>>);

impl SharedFieldOrdinalStats {
    pub fn new(map: JavaHashMap<FieldDataStatsGlobalOrdinalFieldStats>) -> Self {
        SharedFieldOrdinalStats(Arc::new(Mutex::new(map)))
    }

    /// The map as it is now.
    pub fn snapshot(&self) -> JavaHashMap<FieldDataStatsGlobalOrdinalFieldStats> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl PartialEq for SharedFieldOrdinalStats {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.snapshot() == other.snapshot()
    }
}

/// FieldDataStats.GlobalOrdinalsStats
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FieldDataStatsGlobalOrdinalsStats {
    pub build_time_millis: i64,
    pub field_global_ordinals_stats: Option<SharedFieldOrdinalStats>,
}

impl FieldDataStatsGlobalOrdinalsStats {
    /// add: build times summed; per field the times summed and the value
    /// counts maxed (HashMap.merge into this side's map, which may be
    /// another stats' map adopted earlier); with no map of its own this
    /// side adopts the other's.
    pub fn add(&mut self, other: &FieldDataStatsGlobalOrdinalsStats) {
        self.build_time_millis += other.build_time_millis;
        match (&self.field_global_ordinals_stats, &other.field_global_ordinals_stats) {
            (Some(mine), Some(theirs)) => {
                // (a map merged into itself: its entries as they were)
                let theirs = theirs.snapshot();
                let mut mine = mine.0.lock().unwrap_or_else(|e| e.into_inner());
                for (field, value) in theirs.iter() {
                    mine.merge(field, *value, |v1, v2| FieldDataStatsGlobalOrdinalFieldStats {
                        total_building_time: v1.total_building_time + v2.total_building_time,
                        value_count: v1.value_count.max(v2.value_count),
                    });
                }
            }
            (None, Some(theirs)) => self.field_global_ordinals_stats = Some(theirs.clone()),
            _ => {}
        }
    }
}

/// FieldDataStats
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FieldDataStats {
    pub memory_size: i64,
    pub evictions: i64,
    /// Present when the request named fielddata fields.
    pub fields: Option<FieldMemoryStats>,
    pub global_ordinals_stats: FieldDataStatsGlobalOrdinalsStats,
}

impl FieldDataStats {
    pub fn add(&mut self, other: &FieldDataStats) {
        self.memory_size += other.memory_size;
        self.evictions += other.evictions;
        if let Some(theirs) = &other.fields {
            match &mut self.fields {
                None => self.fields = Some(theirs.copy()),
                Some(mine) => mine.add(theirs),
            }
        }
        self.global_ordinals_stats.add(&other.global_ordinals_stats);
    }

    pub fn to_xcontent(&self, b: &mut XContentBuilder, _params: &StatsParams) {
        b.start_object(Some("fielddata"));
        b.human_readable_bytes("memory_size_in_bytes", "memory_size", self.memory_size);
        b.field_i64("evictions", self.evictions);
        if let Some(fields) = &self.fields {
            fields.to_xcontent(b, "fields", "memory_size_in_bytes", "memory_size");
        }
        b.start_object(Some("global_ordinals"));
        b.human_readable_time_millis("build_time_in_millis", "build_time", self.global_ordinals_stats.build_time_millis);
        if let Some(per_field) = &self.global_ordinals_stats.field_global_ordinals_stats {
            let per_field = per_field.snapshot();
            b.start_object(Some("fields"));
            for (field, value) in per_field.iter() {
                b.start_object(Some(field));
                b.human_readable_time_millis("build_time_in_millis", "build_time", value.total_building_time);
                b.field_i64("shard_max_value_count", value.value_count);
                b.end_object();
            }
            b.end_object();
        }
        b.end_object();
        b.end_object();
    }
}

/// CompletionStats
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CompletionStats {
    pub size_in_bytes: i64,
    /// Present when the request named completion fields.
    pub fields: Option<FieldMemoryStats>,
}

impl CompletionStats {
    pub fn add(&mut self, other: &CompletionStats) {
        self.size_in_bytes += other.size_in_bytes;
        if let Some(theirs) = &other.fields {
            match &mut self.fields {
                None => self.fields = Some(theirs.copy()),
                Some(mine) => mine.add(theirs),
            }
        }
    }

    pub fn to_xcontent(&self, b: &mut XContentBuilder, _params: &StatsParams) {
        b.start_object(Some("completion"));
        b.human_readable_bytes("size_in_bytes", "size", self.size_in_bytes);
        if let Some(fields) = &self.fields {
            fields.to_xcontent(b, "fields", "size_in_bytes", "size");
        }
        b.end_object();
    }
}

/// LuceneFilesExtensions: a Lucene file extension, its description, and
/// whether it is metadata / should be memory-mapped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LuceneFilesExtension {
    pub extension: &'static str,
    pub description: &'static str,
    pub metadata: bool,
    pub mmap: bool,
}

const fn ext(extension: &'static str, description: &'static str, metadata: bool, mmap: bool) -> LuceneFilesExtension {
    LuceneFilesExtension { extension, description, metadata, mmap }
}

/// LuceneFilesExtensions.values()
pub const LUCENE_FILES_EXTENSIONS: [LuceneFilesExtension; 54] = [
    ext("bfi", "BloomFilter Index", false, true),
    ext("bfm", "BloomFilter Metadata", true, false),
    ext("cfe", "Compound Files Entries", true, false),
    ext("cfs", "Compound Files", false, true),
    ext("cmp", "Completion Index", true, false),
    ext("dii", "Points Index", false, false),
    ext("dim", "Points", false, true),
    ext("doc", "Frequencies", false, true),
    ext("dvd", "DocValues", false, true),
    ext("dvm", "DocValues Metadata", true, false),
    ext("dvs", "DocValues Skip data", true, true),
    ext("cnd", "ColumNAR Data", false, true),
    ext("cnm", "ColumNAR Metadata", true, false),
    ext("cna", "ColumNAR Addressing", false, true),
    ext("cnl", "ColumNAR Lengths", false, true),
    ext("cnn", "ColumNAR Navigation", true, true),
    ext("cns", "ColumNAR Skip data", true, true),
    ext("fdm", "Field Metadata", true, false),
    ext("fdt", "Field Data", false, false),
    ext("fdx", "Field Index", false, false),
    ext("fnm", "Fields", true, false),
    ext("kdd", "Points", false, true),
    ext("kdi", "Points Index", false, true),
    ext("kdm", "Points Metadata", true, false),
    ext("liv", "Live Documents", false, false),
    ext("lkp", "Completion Dictionary", false, false),
    ext("nvd", "Norms", false, true),
    ext("nvm", "Norms Metadata", true, false),
    ext("pay", "Payloads", false, false),
    ext("pos", "Positions", false, false),
    ext("psm", "Postings Metadata", true, false),
    ext("si", "Segment Info", true, false),
    ext("tim", "Term Dictionary", false, true),
    ext("tip", "Term Index", false, true),
    ext("tmd", "Term Dictionary Metadata", true, false),
    ext("tmp", "Temporary File", false, true),
    ext("tvd", "Term Vector Documents", false, false),
    ext("tvf", "Term Vector Fields", false, false),
    ext("tvm", "Term Vector Metadata", true, false),
    ext("tvx", "Term Vector Index", false, false),
    ext("vec", "Vector Data", false, true),
    ext("vex", "Vector Index", false, true),
    ext("vem", "Vector Metadata", true, false),
    ext("vemf", "Flat Vector Metadata", true, false),
    ext("vemq", "Scalar Quantized Vector Metadata", true, false),
    ext("veq", "Scalar Quantized Vector Data", false, true),
    ext("vemb", "Binarized Vector Metadata", true, false),
    ext("veb", "Binarized Vector Data", false, true),
    ext("vfi", "Vector Format Information", true, false),
    ext("mivf", "IVF Metadata", true, false),
    ext("cenivf", "IVF Centroid Data", false, true),
    ext("clivf", "IVF Cluster Data", false, true),
    ext("sfbfm", "Stored field bloom filter metadata", true, false),
    ext("sfbf", "Stored field bloom filter bitset", false, true),
];

/// LuceneFilesExtensions.fromExtension: None for an empty or unknown
/// extension (production builds run without the assertion).
pub fn lucene_files_extension(extension: &str) -> Option<&'static LuceneFilesExtension> {
    if extension.is_empty() {
        return None;
    }
    LUCENE_FILES_EXTENSIONS.iter().find(|e| e.extension == extension)
}

/// SegmentsStats.FileStats: the files of one extension.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SegmentsStatsFileStats {
    pub ext: String,
    pub total: i64,
    pub count: i64,
    pub min: i64,
    pub max: i64,
}

impl SegmentsStatsFileStats {
    /// FileStats.merge (Math.addExact: a long overflow is an error).
    pub fn merge(o1: SegmentsStatsFileStats, o2: SegmentsStatsFileStats) -> SegmentsStatsFileStats {
        SegmentsStatsFileStats {
            total: o1.total.checked_add(o2.total).expect("long overflow"),
            count: o1.count.checked_add(o2.count).expect("long overflow"),
            min: o1.min.min(o2.min),
            max: o1.max.max(o2.max),
            ext: o1.ext,
        }
    }

    /// Named by the extension, "others" for one LuceneFilesExtensions does
    /// not know (several unknown extensions repeat the key).
    pub fn to_xcontent(&self, b: &mut XContentBuilder, _params: &StatsParams) {
        let rounded_average = if self.count > 0 { round_f64(self.total as f64 / self.count as f64) } else { 0 };
        let (name, desc) = match lucene_files_extension(&self.ext) {
            Some(e) => (e.extension, e.description),
            None => ("others", "Others"),
        };
        b.start_object(Some(name));
        b.field_str("description", desc);
        b.human_readable_bytes("size_in_bytes", "size", self.total);
        b.human_readable_bytes("min_size_in_bytes", "min_size", self.min);
        b.human_readable_bytes("max_size_in_bytes", "max_size", self.max);
        b.human_readable_bytes("average_size_in_bytes", "average_size", rounded_average);
        b.field_i64("count", self.count);
        b.end_object();
    }
}

/// SegmentsStats. The memory figures Lucene no longer reports are written
/// as constant zeros.
#[derive(Debug, Clone, PartialEq)]
pub struct SegmentsStats {
    pub count: i64,
    pub index_writer_memory_in_bytes: i64,
    pub version_map_memory_in_bytes: i64,
    /// Long.MIN_VALUE until a shard reports one.
    pub max_unsafe_auto_id_timestamp: i64,
    pub bitset_memory_in_bytes: i64,
    /// File sizes by extension, a HashMap: filled only with
    /// include_segment_file_sizes, rendered (possibly empty) always.
    pub files: JavaHashMap<SegmentsStatsFileStats>,
}

impl Default for SegmentsStats {
    fn default() -> Self {
        Self {
            count: 0,
            index_writer_memory_in_bytes: 0,
            version_map_memory_in_bytes: 0,
            max_unsafe_auto_id_timestamp: i64::MIN,
            bitset_memory_in_bytes: 0,
            files: JavaHashMap::new(),
        }
    }
}

impl SegmentsStats {
    /// add(long count)
    pub fn add_count(&mut self, count: i64) {
        self.count += count;
    }

    pub fn add_index_writer_memory_in_bytes(&mut self, bytes: i64) {
        self.index_writer_memory_in_bytes += bytes;
    }

    pub fn add_version_map_memory_in_bytes(&mut self, bytes: i64) {
        self.version_map_memory_in_bytes += bytes;
    }

    pub fn update_max_unsafe_auto_id_timestamp(&mut self, max_unsafe_auto_id_timestamp: i64) {
        self.max_unsafe_auto_id_timestamp = max_unsafe_auto_id_timestamp.max(self.max_unsafe_auto_id_timestamp);
    }

    pub fn add_bitset_memory_in_bytes(&mut self, bytes: i64) {
        self.bitset_memory_in_bytes += bytes;
    }

    /// addFiles: each entry merged in, in the given map's order. (A
    /// segment's map is built by Engine.getSegmentFileSizes with
    /// `JavaHashMap::new()` and one put per file: a second file of an
    /// extension replaces the first.)
    pub fn add_files(&mut self, new_files: &JavaHashMap<SegmentsStatsFileStats>) {
        for (ext, stats) in new_files.iter() {
            self.files.merge(ext, stats.clone(), SegmentsStatsFileStats::merge);
        }
    }

    pub fn clear_files(&mut self) {
        self.files.clear();
    }

    pub fn add(&mut self, other: &SegmentsStats) {
        self.update_max_unsafe_auto_id_timestamp(other.max_unsafe_auto_id_timestamp);
        self.add_count(other.count);
        self.add_index_writer_memory_in_bytes(other.index_writer_memory_in_bytes);
        self.add_version_map_memory_in_bytes(other.version_map_memory_in_bytes);
        self.add_bitset_memory_in_bytes(other.bitset_memory_in_bytes);
        self.add_files(&other.files);
    }

    pub fn to_xcontent(&self, b: &mut XContentBuilder, params: &StatsParams) {
        b.start_object(Some("segments"));
        b.field_i64("count", self.count);
        b.human_readable_bytes("memory_in_bytes", "memory", 0);
        b.human_readable_bytes("terms_memory_in_bytes", "terms_memory", 0);
        b.human_readable_bytes("stored_fields_memory_in_bytes", "stored_fields_memory", 0);
        b.human_readable_bytes("term_vectors_memory_in_bytes", "term_vectors_memory", 0);
        b.human_readable_bytes("norms_memory_in_bytes", "norms_memory", 0);
        b.human_readable_bytes("points_memory_in_bytes", "points_memory", 0);
        b.human_readable_bytes("doc_values_memory_in_bytes", "doc_values_memory", 0);
        b.human_readable_bytes("index_writer_memory_in_bytes", "index_writer_memory", self.index_writer_memory_in_bytes);
        b.human_readable_bytes("version_map_memory_in_bytes", "version_map_memory", self.version_map_memory_in_bytes);
        b.human_readable_bytes("fixed_bit_set_memory_in_bytes", "fixed_bit_set", self.bitset_memory_in_bytes);
        b.field_i64("max_unsafe_auto_id_timestamp", self.max_unsafe_auto_id_timestamp);
        b.start_object(Some("file_sizes"));
        for (_, file_stats) in self.files.iter() {
            file_stats.to_xcontent(b, params);
        }
        b.end_object();
        b.end_object();
    }
}

/// TranslogStats
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TranslogStats {
    pub translog_size_in_bytes: i64,
    pub number_of_operations: i32,
    pub uncommitted_size_in_bytes: i64,
    pub uncommitted_operations: i32,
    pub earliest_last_modified_age: i64,
}

impl TranslogStats {
    /// new TranslogStats(...): every figure must be >= 0.
    pub fn new(
        number_of_operations: i32,
        translog_size_in_bytes: i64,
        uncommitted_operations: i32,
        uncommitted_size_in_bytes: i64,
        earliest_last_modified_age: i64,
    ) -> Result<Self, EsException> {
        let check = |ok: bool, what: &str| {
            if ok {
                Ok(())
            } else {
                Err(EsException::illegal_argument(format!("{what} must be >= 0")))
            }
        };
        check(number_of_operations >= 0, "numberOfOperations")?;
        check(translog_size_in_bytes >= 0, "translogSizeInBytes")?;
        check(uncommitted_operations >= 0, "uncommittedOperations")?;
        check(uncommitted_size_in_bytes >= 0, "uncommittedSizeInBytes")?;
        check(earliest_last_modified_age >= 0, "earliestLastModifiedAge")?;
        Ok(Self {
            translog_size_in_bytes,
            number_of_operations,
            uncommitted_size_in_bytes,
            uncommitted_operations,
            earliest_last_modified_age,
        })
    }

    /// add: sums, except the earliest age, the smaller one (a zero side
    /// taking the other's).
    pub fn add(&mut self, other: &TranslogStats) {
        self.number_of_operations = self.number_of_operations.wrapping_add(other.number_of_operations);
        self.translog_size_in_bytes += other.translog_size_in_bytes;
        self.uncommitted_operations = self.uncommitted_operations.wrapping_add(other.uncommitted_operations);
        self.uncommitted_size_in_bytes += other.uncommitted_size_in_bytes;
        if self.earliest_last_modified_age == 0 {
            self.earliest_last_modified_age = other.earliest_last_modified_age;
        } else {
            self.earliest_last_modified_age = self.earliest_last_modified_age.min(other.earliest_last_modified_age);
        }
    }

    pub fn to_xcontent(&self, b: &mut XContentBuilder, _params: &StatsParams) {
        b.start_object(Some("translog"));
        b.field_i64("operations", self.number_of_operations as i64);
        b.human_readable_bytes("size_in_bytes", "size", self.translog_size_in_bytes);
        b.field_i64("uncommitted_operations", self.uncommitted_operations as i64);
        b.human_readable_bytes("uncommitted_size_in_bytes", "uncommitted_size", self.uncommitted_size_in_bytes);
        b.field_i64("earliest_last_modified_age", self.earliest_last_modified_age);
        b.end_object();
    }
}

/// RequestCacheStats
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RequestCacheStats {
    pub memory_size: i64,
    pub evictions: i64,
    pub hit_count: i64,
    pub miss_count: i64,
}

impl RequestCacheStats {
    pub fn add(&mut self, other: &RequestCacheStats) {
        self.memory_size += other.memory_size;
        self.evictions += other.evictions;
        self.hit_count += other.hit_count;
        self.miss_count += other.miss_count;
    }

    pub fn to_xcontent(&self, b: &mut XContentBuilder, _params: &StatsParams) {
        b.start_object(Some("request_cache"));
        b.human_readable_bytes("memory_size_in_bytes", "memory_size", self.memory_size);
        b.field_i64("evictions", self.evictions);
        b.field_i64("hit_count", self.hit_count);
        b.field_i64("miss_count", self.miss_count);
        b.end_object();
    }
}

/// RecoveryStats
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RecoveryStats {
    pub current_as_source: i32,
    pub current_as_source_queued: i32,
    pub current_as_target: i32,
    pub current_as_target_queued: i32,
    pub current_from_store: i32,
    pub current_from_store_queued: i32,
    pub throttle_time_in_nanos: i64,
}

impl RecoveryStats {
    /// add: the current counts and the throttle time.
    pub fn add(&mut self, other: &RecoveryStats) {
        self.current_as_source = self.current_as_source.wrapping_add(other.current_as_source);
        self.current_as_source_queued = self.current_as_source_queued.wrapping_add(other.current_as_source_queued);
        self.current_as_target = self.current_as_target.wrapping_add(other.current_as_target);
        self.current_as_target_queued = self.current_as_target_queued.wrapping_add(other.current_as_target_queued);
        self.current_from_store = self.current_from_store.wrapping_add(other.current_from_store);
        self.current_from_store_queued = self.current_from_store_queued.wrapping_add(other.current_from_store_queued);
        self.add_totals(other);
    }

    /// addTotals: only the throttle time.
    pub fn add_totals(&mut self, other: &RecoveryStats) {
        self.throttle_time_in_nanos += other.throttle_time_in_nanos;
    }

    /// noCurrentRecoveries()
    pub fn no_current_recoveries(&self) -> bool {
        self.current_as_source == 0
            && self.current_as_target == 0
            && self.current_as_source_queued == 0
            && self.current_as_target_queued == 0
            && self.current_from_store == 0
            && self.current_from_store_queued == 0
    }

    pub fn to_xcontent(&self, b: &mut XContentBuilder, _params: &StatsParams) {
        b.start_object(Some("recovery"));
        b.field_i64("current_as_source", self.current_as_source as i64);
        b.field_i64("current_as_source_queued", self.current_as_source_queued as i64);
        b.field_i64("current_as_target", self.current_as_target as i64);
        b.field_i64("current_as_target_queued", self.current_as_target_queued as i64);
        b.field_i64("current_from_store", self.current_from_store as i64);
        b.field_i64("current_from_store_queued", self.current_from_store_queued as i64);
        b.human_readable_time_nanos("throttle_time_in_millis", "throttle_time", self.throttle_time_in_nanos);
        b.end_object();
    }
}

/// BulkStats
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BulkStats {
    pub total_operations: i64,
    pub total_time_in_millis: i64,
    pub total_size_in_bytes: i64,
    pub avg_time_in_millis: i64,
    pub avg_size_in_bytes: i64,
}

impl BulkStats {
    pub fn add(&mut self, other: &BulkStats) {
        self.add_totals(other);
    }

    /// addTotals: the averages re-weighted by operation count (integer
    /// division), then the totals summed.
    pub fn add_totals(&mut self, other: &BulkStats) {
        if self.total_operations > 0 || other.total_operations > 0 {
            let operations = self.total_operations + other.total_operations;
            self.avg_time_in_millis = (self.avg_time_in_millis * self.total_operations
                + other.avg_time_in_millis * other.total_operations)
                / operations;
            self.avg_size_in_bytes = (self.avg_size_in_bytes * self.total_operations
                + other.avg_size_in_bytes * other.total_operations)
                / operations;
        }
        self.total_operations += other.total_operations;
        self.total_time_in_millis += other.total_time_in_millis;
        self.total_size_in_bytes += other.total_size_in_bytes;
    }

    pub fn to_xcontent(&self, b: &mut XContentBuilder, _params: &StatsParams) {
        b.start_object(Some("bulk"));
        b.field_i64("total_operations", self.total_operations);
        b.human_readable_time_millis("total_time_in_millis", "total_time", self.total_time_in_millis);
        b.field_i64("total_size_in_bytes", self.total_size_in_bytes);
        b.human_readable_time_millis("avg_time_in_millis", "avg_time", self.avg_time_in_millis);
        b.field_i64("avg_size_in_bytes", self.avg_size_in_bytes);
        b.end_object();
    }
}

/// NodeMappingStats (the Mappings flag; node-level only: shard-level
/// stats never carry it).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NodeMappingStats {
    pub total_count: i64,
    pub total_estimated_overhead: i64,
    pub total_segments: i64,
    pub total_segment_fields: i64,
}

impl NodeMappingStats {
    pub fn add(&mut self, other: &NodeMappingStats) {
        self.total_count += other.total_count;
        self.total_estimated_overhead += other.total_estimated_overhead;
        self.total_segments += other.total_segments;
        self.total_segment_fields += other.total_segment_fields;
    }

    pub fn to_xcontent(&self, b: &mut XContentBuilder, _params: &StatsParams) {
        b.start_object(Some("mappings"));
        b.field_i64("total_count", self.total_count);
        b.human_readable_bytes(
            "total_estimated_overhead_in_bytes",
            "total_estimated_overhead",
            self.total_estimated_overhead,
        );
        b.field_i64("total_segments", self.total_segments);
        b.field_i64("total_segment_fields", self.total_segment_fields);
        let average = if self.total_segments == 0 { 0 } else { self.total_segment_fields / self.total_segments };
        b.field_i64("average_fields_per_segment", average);
        b.end_object();
    }
}

/// QuantEncoding, as far as the calibration stats show it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QuantEncoding {
    OneBit4BitQuery,
    TwoBit4BitQuery,
    FourBitSymmetric,
    SevenBitSymmetric,
    OneBit1BitQuery,
}

impl QuantEncoding {
    pub fn bits(self) -> i8 {
        match self {
            QuantEncoding::OneBit4BitQuery | QuantEncoding::OneBit1BitQuery => 1,
            QuantEncoding::TwoBit4BitQuery => 2,
            QuantEncoding::FourBitSymmetric => 4,
            QuantEncoding::SevenBitSymmetric => 7,
        }
    }

    pub fn query_bits(self) -> i8 {
        match self {
            QuantEncoding::OneBit4BitQuery | QuantEncoding::TwoBit4BitQuery | QuantEncoding::FourBitSymmetric => 4,
            QuantEncoding::SevenBitSymmetric => 7,
            QuantEncoding::OneBit1BitQuery => 1,
        }
    }
}

/// SegmentCalibrationParameters (its only kind, Osq). Equality is the
/// record's: the float compared as Float.compare does (NaN equals NaN).
#[derive(Debug, Clone, Copy)]
pub enum SegmentCalibrationParameters {
    Osq { encoding: Option<QuantEncoding>, precondition: bool, oversample: f32 },
}

impl Default for SegmentCalibrationParameters {
    /// `new Osq(null, false, Float.NaN)`: what an uncalibrated entry reads as.
    fn default() -> Self {
        SegmentCalibrationParameters::Osq { encoding: None, precondition: false, oversample: f32::NAN }
    }
}

impl PartialEq for SegmentCalibrationParameters {
    fn eq(&self, other: &Self) -> bool {
        let float_bits = |f: f32| if f.is_nan() { 0x7fc0_0000 } else { f.to_bits() };
        let (
            SegmentCalibrationParameters::Osq { encoding: e1, precondition: p1, oversample: o1 },
            SegmentCalibrationParameters::Osq { encoding: e2, precondition: p2, oversample: o2 },
        ) = (self, other);
        e1 == e2 && p1 == p2 && float_bits(*o1) == float_bits(*o2)
    }
}

impl SegmentCalibrationParameters {
    pub fn calibrated(&self) -> bool {
        let SegmentCalibrationParameters::Osq { oversample, .. } = self;
        !oversample.is_nan()
    }

    pub fn type_name(&self) -> &'static str {
        "osq"
    }

    /// toXContent(builder): the fields, without an enclosing object.
    pub fn to_xcontent(&self, b: &mut XContentBuilder) {
        let SegmentCalibrationParameters::Osq { encoding, precondition, oversample } = self;
        // Java dereferences the encoding here; an Osq with none has no bits
        if let Some(encoding) = encoding {
            b.field_i64("bits", encoding.bits() as i64);
            b.field_i64("query_bits", encoding.query_bits() as i64);
        }
        b.field_bool("precondition", *precondition);
        b.field_f32("oversample", *oversample);
    }
}

/// DenseVectorStats.AutoCalibrationEntry
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DenseVectorStatsAutoCalibrationEntry {
    pub parameters: SegmentCalibrationParameters,
    pub number_of_vectors: i64,
    pub size_in_bytes: i64,
    pub number_of_segments: i32,
}

impl DenseVectorStatsAutoCalibrationEntry {
    /// accumulate(other): the counts summed, the parameters kept.
    pub fn accumulate(&self, other: &DenseVectorStatsAutoCalibrationEntry) -> DenseVectorStatsAutoCalibrationEntry {
        DenseVectorStatsAutoCalibrationEntry {
            parameters: self.parameters,
            number_of_vectors: self.number_of_vectors + other.number_of_vectors,
            size_in_bytes: self.size_in_bytes + other.size_in_bytes,
            number_of_segments: self.number_of_segments.wrapping_add(other.number_of_segments),
        }
    }

    pub fn to_xcontent(&self, b: &mut XContentBuilder) {
        b.start_object(None);
        b.field_bool("calibrated", self.parameters.calibrated());
        b.field_str("type", self.parameters.type_name());
        b.field_i64("number_of_vectors", self.number_of_vectors);
        b.human_readable_bytes("size_in_bytes", "size", self.size_in_bytes);
        b.field_i64("number_of_segments", self.number_of_segments as i64);
        if self.parameters.calibrated() {
            b.start_object(Some("parameters"));
            self.parameters.to_xcontent(b);
            b.end_object();
        }
        b.end_object();
    }
}

/// DenseVectorStats. Both maps render by sorted key (or are only summed),
/// so sorted maps stand in for Java's.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DenseVectorStats {
    pub value_count: i64,
    /// offHeapStats: field -> file extension -> desired off-heap bytes.
    pub off_heap_stats: Option<BTreeMap<String, BTreeMap<String, i64>>>,
    /// calibrationStats: field -> one entry per distinct parameter set.
    pub calibration_stats: Option<BTreeMap<String, Vec<DenseVectorStatsAutoCalibrationEntry>>>,
}

impl DenseVectorStats {
    /// add: value counts summed; off-heap sizes summed per field and
    /// extension; calibration entries merged per field by parameters.
    /// (Java merges those entries through a HashMap keyed by the
    /// parameters, whose hash involves the encoding enum's identity hash:
    /// its order varies between JVM runs. They stay in first-seen order
    /// here.)
    pub fn add(&mut self, other: &DenseVectorStats) {
        self.value_count += other.value_count;
        if let Some(theirs) = &other.off_heap_stats {
            match &mut self.off_heap_stats {
                None => self.off_heap_stats = Some(theirs.clone()),
                Some(mine) => {
                    for (field, sizes) in theirs {
                        let merged = mine.entry(field.clone()).or_default();
                        for (extension, bytes) in sizes {
                            let slot = merged.entry(extension.clone()).or_insert(0);
                            *slot = slot.wrapping_add(*bytes);
                        }
                    }
                }
            }
        }
        if let Some(theirs) = &other.calibration_stats {
            match &mut self.calibration_stats {
                None => self.calibration_stats = Some(theirs.clone()),
                Some(mine) => {
                    for (field, incoming) in theirs {
                        match mine.get_mut(field) {
                            None => {
                                mine.insert(field.clone(), incoming.clone());
                            }
                            Some(existing) => {
                                let mut merged: Vec<DenseVectorStatsAutoCalibrationEntry> = Vec::new();
                                for e in existing.iter().chain(incoming.iter()) {
                                    match merged.iter_mut().find(|m| m.parameters == e.parameters) {
                                        Some(m) => *m = m.accumulate(e),
                                        None => merged.push(e.clone()),
                                    }
                                }
                                *existing = merged;
                            }
                        }
                    }
                }
            }
        }
    }

    pub fn to_xcontent(&self, b: &mut XContentBuilder, params: &StatsParams) {
        b.start_object(Some("dense_vector"));
        b.field_i64("value_count", self.value_count);
        if params.include_off_heap {
            self.off_heap_to_xcontent(b, params);
        }
        b.end_object();
    }

    /// getTotalsByCategory(): bytes per file extension over all fields.
    fn totals_by_category(&self) -> BTreeMap<String, i64> {
        let mut totals = BTreeMap::new();
        match &self.off_heap_stats {
            None => {
                for extension in ["veb", "vec", "veq", "vex", "cenivf", "clivf"] {
                    totals.insert(extension.to_string(), 0);
                }
            }
            Some(per_field) => {
                for sizes in per_field.values() {
                    for (extension, bytes) in sizes {
                        let slot = totals.entry(extension.clone()).or_insert(0i64);
                        *slot = slot.wrapping_add(*bytes);
                    }
                }
            }
        }
        totals
    }

    fn off_heap_to_xcontent(&self, b: &mut XContentBuilder, params: &StatsParams) {
        let totals = self.totals_by_category();
        let total = |extension: &str| totals.get(extension).copied().unwrap_or(0);
        b.start_object(Some("off_heap"));
        b.human_readable_bytes(
            "total_size_bytes",
            "total_size",
            totals.values().fold(0i64, |a, v| a.wrapping_add(*v)),
        );
        b.human_readable_bytes("total_veb_size_bytes", "total_veb_size", total("veb"));
        b.human_readable_bytes("total_vec_size_bytes", "total_vec_size", total("vec"));
        b.human_readable_bytes("total_veq_size_bytes", "total_veq_size", total("veq"));
        b.human_readable_bytes("total_vex_size_bytes", "total_vex_size", total("vex"));
        b.human_readable_bytes("total_cenivf_size_bytes", "total_cenivf_size", total("cenivf"));
        b.human_readable_bytes("total_clivf_size_bytes", "total_clivf_size", total("clivf"));
        if let Some(per_field) = self.off_heap_stats.as_ref().filter(|m| !m.is_empty()) {
            if params.include_per_field_stats {
                self.per_field_to_xcontent(b, params, per_field);
            }
        }
        b.end_object();
    }

    fn per_field_to_xcontent(
        &self,
        b: &mut XContentBuilder,
        params: &StatsParams,
        per_field: &BTreeMap<String, BTreeMap<String, i64>>,
    ) {
        // the per-field block is named "fielddata" (Fields.FIELDS)
        b.start_object(Some("fielddata"));
        for field in java_sorted(per_field.keys()) {
            let sizes = &per_field[field];
            if sizes.is_empty() {
                continue;
            }
            b.start_object(Some(field));
            for extension in java_sorted(sizes.keys()) {
                b.human_readable_bytes(&format!("{extension}_size_bytes"), &format!("{extension}_size"), sizes[extension]);
            }
            if params.include_auto_calibration {
                let entries = self.calibration_stats.as_ref().and_then(|c| c.get(field.as_str()));
                if let Some(entries) = entries.filter(|e| !e.is_empty()) {
                    b.start_array("auto_calibration");
                    for entry in entries {
                        entry.to_xcontent(b);
                    }
                    b.end_array();
                }
            }
            b.end_object();
        }
        b.end_object();
    }
}

/// SparseVectorStats
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SparseVectorStats {
    pub value_count: i64,
}

impl SparseVectorStats {
    pub fn add(&mut self, other: &SparseVectorStats) {
        self.value_count += other.value_count;
    }

    pub fn to_xcontent(&self, b: &mut XContentBuilder, _params: &StatsParams) {
        b.start_object(Some("sparse_vector"));
        b.field_i64("value_count", self.value_count);
        b.end_object();
    }
}

// ------------------------------------------------------------ CommonStats

/// CommonStats: one optional section per flag.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CommonStats {
    pub docs: Option<DocsStats>,
    pub store: Option<StoreStats>,
    pub indexing: Option<IndexingStats>,
    pub get: Option<GetStats>,
    pub search: Option<SearchStats>,
    pub merge: Option<MergeStats>,
    pub refresh: Option<RefreshStats>,
    pub flush: Option<FlushStats>,
    pub warmer: Option<WarmerStats>,
    pub query_cache: Option<QueryCacheStats>,
    pub field_data: Option<FieldDataStats>,
    pub completion: Option<CompletionStats>,
    pub segments: Option<SegmentsStats>,
    pub translog: Option<TranslogStats>,
    pub request_cache: Option<RequestCacheStats>,
    pub recovery_stats: Option<RecoveryStats>,
    pub bulk: Option<BulkStats>,
    pub shards: Option<ShardCountStats>,
    pub node_mappings: Option<NodeMappingStats>,
    pub dense_vector_stats: Option<DenseVectorStats>,
    pub sparse_vector_stats: Option<SparseVectorStats>,
}

/// CommonStats.add for one section: a missing side starts from the
/// section's empty value, a missing other side changes nothing.
fn add_section<T: Default>(mine: &mut Option<T>, theirs: &Option<T>, add: impl FnOnce(&mut T, &T)) {
    if let Some(theirs) = theirs {
        add(mine.get_or_insert_with(T::default), theirs);
    }
}

impl CommonStats {
    /// new CommonStats(flags): an empty section for each set flag.
    pub fn new(flags: &CommonStatsFlags) -> Self {
        let mut stats = CommonStats::default();
        for flag in flags.get_flags() {
            match flag {
                Flag::Docs => stats.docs = Some(DocsStats::default()),
                Flag::Store => stats.store = Some(StoreStats::default()),
                Flag::Indexing => stats.indexing = Some(IndexingStats::default()),
                Flag::Get => stats.get = Some(GetStats::default()),
                Flag::Search => stats.search = Some(SearchStats::default()),
                Flag::Merge => stats.merge = Some(MergeStats::default()),
                Flag::Refresh => stats.refresh = Some(RefreshStats::default()),
                Flag::Flush => stats.flush = Some(FlushStats::default()),
                Flag::Warmer => stats.warmer = Some(WarmerStats::default()),
                Flag::QueryCache => stats.query_cache = Some(QueryCacheStats::default()),
                Flag::FieldData => stats.field_data = Some(FieldDataStats::default()),
                Flag::Completion => stats.completion = Some(CompletionStats::default()),
                Flag::Segments => stats.segments = Some(SegmentsStats::default()),
                Flag::Translog => stats.translog = Some(TranslogStats::default()),
                Flag::RequestCache => stats.request_cache = Some(RequestCacheStats::default()),
                Flag::Recovery => stats.recovery_stats = Some(RecoveryStats::default()),
                Flag::Bulk => stats.bulk = Some(BulkStats::default()),
                Flag::Shards => stats.shards = Some(ShardCountStats::default()),
                Flag::Mappings => stats.node_mappings = Some(NodeMappingStats::default()),
                Flag::DenseVector => stats.dense_vector_stats = Some(DenseVectorStats::default()),
                Flag::SparseVector => stats.sparse_vector_stats = Some(SparseVectorStats::default()),
            }
        }
        stats
    }

    pub fn add(&mut self, stats: &CommonStats) {
        add_section(&mut self.docs, &stats.docs, DocsStats::add);
        add_section(&mut self.store, &stats.store, StoreStats::add);
        add_section(&mut self.indexing, &stats.indexing, IndexingStats::add);
        add_section(&mut self.get, &stats.get, GetStats::add);
        add_section(&mut self.search, &stats.search, SearchStats::add);
        add_section(&mut self.merge, &stats.merge, MergeStats::add);
        add_section(&mut self.refresh, &stats.refresh, RefreshStats::add);
        add_section(&mut self.flush, &stats.flush, FlushStats::add);
        add_section(&mut self.warmer, &stats.warmer, WarmerStats::add);
        add_section(&mut self.query_cache, &stats.query_cache, QueryCacheStats::add);
        add_section(&mut self.field_data, &stats.field_data, FieldDataStats::add);
        add_section(&mut self.completion, &stats.completion, CompletionStats::add);
        add_section(&mut self.segments, &stats.segments, SegmentsStats::add);
        add_section(&mut self.translog, &stats.translog, TranslogStats::add);
        add_section(&mut self.request_cache, &stats.request_cache, RequestCacheStats::add);
        add_section(&mut self.recovery_stats, &stats.recovery_stats, RecoveryStats::add);
        add_section(&mut self.bulk, &stats.bulk, BulkStats::add);
        add_section(&mut self.shards, &stats.shards, ShardCountStats::add);
        add_section(&mut self.node_mappings, &stats.node_mappings, NodeMappingStats::add);
        add_section(&mut self.dense_vector_stats, &stats.dense_vector_stats, DenseVectorStats::add);
        add_section(&mut self.sparse_vector_stats, &stats.sparse_vector_stats, SparseVectorStats::add);
    }

    /// getTotalMemory(): fielddata + query cache + index writer + version
    /// map, in bytes.
    pub fn total_memory_in_bytes(&self) -> i64 {
        let mut size = 0;
        if let Some(field_data) = &self.field_data {
            size += field_data.memory_size;
        }
        if let Some(query_cache) = &self.query_cache {
            size += query_cache.ram_bytes_used;
        }
        if let Some(segments) = &self.segments {
            size += segments.index_writer_memory_in_bytes + segments.version_map_memory_in_bytes;
        }
        size
    }

    /// The sections present, without an enclosing object.
    pub fn to_xcontent(&self, b: &mut XContentBuilder, params: &StatsParams) {
        if let Some(s) = &self.docs {
            s.to_xcontent(b, params);
        }
        if let Some(s) = &self.shards {
            s.to_xcontent(b, params);
        }
        if let Some(s) = &self.store {
            s.to_xcontent(b, params);
        }
        if let Some(s) = &self.indexing {
            s.to_xcontent(b, params);
        }
        if let Some(s) = &self.get {
            s.to_xcontent(b, params);
        }
        if let Some(s) = &self.search {
            s.to_xcontent(b, params);
        }
        if let Some(s) = &self.merge {
            s.to_xcontent(b, params);
        }
        if let Some(s) = &self.refresh {
            s.to_xcontent(b, params);
        }
        if let Some(s) = &self.flush {
            s.to_xcontent(b, params);
        }
        if let Some(s) = &self.warmer {
            s.to_xcontent(b, params);
        }
        if let Some(s) = &self.query_cache {
            s.to_xcontent(b, params);
        }
        if let Some(s) = &self.field_data {
            s.to_xcontent(b, params);
        }
        if let Some(s) = &self.completion {
            s.to_xcontent(b, params);
        }
        if let Some(s) = &self.segments {
            s.to_xcontent(b, params);
        }
        if let Some(s) = &self.translog {
            s.to_xcontent(b, params);
        }
        if let Some(s) = &self.request_cache {
            s.to_xcontent(b, params);
        }
        if let Some(s) = &self.recovery_stats {
            s.to_xcontent(b, params);
        }
        if let Some(s) = &self.bulk {
            s.to_xcontent(b, params);
        }
        if let Some(s) = &self.node_mappings {
            s.to_xcontent(b, params);
        }
        if let Some(s) = &self.dense_vector_stats {
            s.to_xcontent(b, params);
        }
        if let Some(s) = &self.sparse_vector_stats {
            s.to_xcontent(b, params);
        }
    }
}

// ------------------------------------------------------------- ShardStats

/// CommitStats: the shard's last Lucene commit.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CommitStats {
    /// The commit user data in rendering order. (ES copies it with
    /// Map.copyOf, whose iteration order is salted per JVM run: no order
    /// is reproducible; the given one is written.)
    pub user_data: Vec<(String, String)>,
    /// SegmentInfos.getLastGeneration()
    pub generation: i64,
    /// The commit id, base64 (with padding).
    pub id: String,
    pub num_docs: i32,
    /// The number of segments (not rendered).
    pub num_leaves: i32,
}

impl CommitStats {
    pub fn to_xcontent(&self, b: &mut XContentBuilder, _params: &StatsParams) {
        b.start_object(Some("commit"));
        b.field_str("id", &self.id);
        b.field_i64("generation", self.generation);
        b.start_object(Some("user_data"));
        for (key, value) in &self.user_data {
            b.field_str(key, value);
        }
        b.end_object();
        b.field_i64("num_docs", self.num_docs as i64);
        b.end_object();
    }
}

/// SeqNoStats
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SeqNoStats {
    pub max_seq_no: i64,
    pub local_checkpoint: i64,
    pub global_checkpoint: i64,
}

impl SeqNoStats {
    pub fn to_xcontent(&self, b: &mut XContentBuilder, _params: &StatsParams) {
        b.start_object(Some("seq_no"));
        b.field_i64("max_seq_no", self.max_seq_no);
        b.field_i64("local_checkpoint", self.local_checkpoint);
        b.field_i64("global_checkpoint", self.global_checkpoint);
        b.end_object();
    }
}

/// RetentionLeaseStats
#[derive(Debug, Clone, PartialEq)]
pub struct RetentionLeaseStats {
    /// The leases in their collection's (insertion) order.
    pub retention_leases: RetentionLeases,
}

impl RetentionLeaseStats {
    pub fn to_xcontent(&self, b: &mut XContentBuilder, _params: &StatsParams) {
        b.start_object(Some("retention_leases"));
        b.field_i64("primary_term", self.retention_leases.primary_term);
        b.field_i64("version", self.retention_leases.version);
        b.start_array("leases");
        for lease in &self.retention_leases.leases {
            b.start_object(None);
            b.field_str("id", &lease.id);
            b.field_i64("retaining_seq_no", lease.retaining_sequence_number);
            b.field_i64("timestamp", lease.timestamp);
            b.field_str("source", &lease.source);
            b.end_object();
        }
        b.end_array();
        b.end_object();
    }
}

/// The ShardRouting fields ShardStats prints.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShardStatsRouting {
    /// ShardRoutingState's name: "UNASSIGNED", "INITIALIZING", "STARTED"
    /// or "RELOCATING".
    pub state: String,
    pub primary: bool,
    /// currentNodeId(): null when unassigned.
    pub current_node_id: Option<String>,
    /// relocatingNodeId(): null unless relocating.
    pub relocating_node_id: Option<String>,
}

/// ShardStats: one shard copy's stats.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShardStats {
    pub shard_routing: ShardStatsRouting,
    pub common_stats: CommonStats,
    pub commit_stats: Option<CommitStats>,
    pub seq_no_stats: Option<SeqNoStats>,
    pub retention_lease_stats: Option<RetentionLeaseStats>,
    /// ShardPath.getRootDataPath().toString()
    pub data_path: String,
    /// ShardPath.getRootStatePath().toString()
    pub state_path: String,
    pub is_custom_data_path: bool,
    pub is_search_idle: bool,
    /// Milliseconds since the shard last saw a search.
    pub search_idle_time: i64,
}

impl ShardStats {
    /// The fields, without an enclosing object (IndicesStatsResponse
    /// wraps each shard copy in one).
    pub fn to_xcontent(&self, b: &mut XContentBuilder, params: &StatsParams) {
        b.start_object(Some("routing"));
        b.field_str("state", &self.shard_routing.state);
        b.field_bool("primary", self.shard_routing.primary);
        b.field_opt_str("node", self.shard_routing.current_node_id.as_deref());
        b.field_opt_str("relocating_node", self.shard_routing.relocating_node_id.as_deref());
        b.end_object();
        self.common_stats.to_xcontent(b, params);
        if let Some(commit) = &self.commit_stats {
            commit.to_xcontent(b, params);
        }
        if let Some(seq_no) = &self.seq_no_stats {
            seq_no.to_xcontent(b, params);
        }
        if let Some(leases) = &self.retention_lease_stats {
            leases.to_xcontent(b, params);
        }
        b.start_object(Some("shard_path"));
        b.field_str("state_path", &self.state_path);
        b.field_str("data_path", &self.data_path);
        b.field_bool("is_custom_data_path", self.is_custom_data_path);
        b.end_object();
        b.field_bool("search_idle", self.is_search_idle);
        b.field_i64("search_idle_time", self.search_idle_time);
    }
}

// ------------------------------------------- ExponentiallyWeightedMovingRate

/// ExponentiallyWeightedMovingRate: a rate of increments over time in
/// which an increment `timeAgo` old weighs exp(-lambda * timeAgo). The
/// formulas are those of the Java class, evaluated in the same order.
/// (Math.exp / Math.expm1 are specified to within an ulp; Rust's exp /
/// exp_m1 stand in for them.)
#[derive(Debug, Clone, PartialEq)]
pub struct ExponentiallyWeightedMovingRate {
    pub lambda: f64,
    pub start_time: i64,
    pub rate: f64,
    pub last_time: i64,
    pub waiting_for_first_increment: bool,
}

impl ExponentiallyWeightedMovingRate {
    /// new ExponentiallyWeightedMovingRate(lambda, startTime): lambda is
    /// in the inverse of the time unit (ln 2 / half-life). Java throws
    /// IllegalArgumentException for a negative lambda; so does this
    /// (panics); `try_new` returns the error instead.
    pub fn new(lambda: f64, start_time: i64) -> Self {
        match Self::try_new(lambda, start_time) {
            Ok(rate) => rate,
            Err(e) => panic!("{e:?}"),
        }
    }

    /// The constructor's check as an error: "lambda must be non-negative
    /// but was <lambda>".
    pub fn try_new(lambda: f64, start_time: i64) -> Result<Self, EsException> {
        if lambda < 0.0 {
            return Err(EsException::illegal_argument(format!(
                "lambda must be non-negative but was {}",
                java_double(lambda)
            )));
        }
        Ok(Self { lambda, rate: f64::NAN, start_time, last_time: 0, waiting_for_first_increment: true })
    }

    /// getRate(time): zero before the first increment; for a time not
    /// after the last increment, the rate then.
    pub fn get_rate(&self, time: i64) -> f64 {
        if self.waiting_for_first_increment {
            0.0
        } else if time <= self.last_time {
            self.rate
        } else {
            self.exp_helper(self.last_time.wrapping_sub(self.start_time) as f64)
                * (-1.0 * self.lambda * time.wrapping_sub(self.last_time) as f64).exp()
                * self.rate
                / self.exp_helper(time.wrapping_sub(self.start_time) as f64)
        }
    }

    /// calculateRateSince(currentTime, currentRate, oldTime, oldRate): the
    /// rate at currentTime counting only the increments after oldTime.
    pub fn calculate_rate_since(&self, current_time: i64, current_rate: f64, old_time: i64, old_rate: f64) -> f64 {
        let old_time = if old_time < self.start_time { self.start_time } else { old_time };
        if current_time <= old_time {
            return 0.0;
        }
        (self.exp_helper(current_time.wrapping_sub(self.start_time) as f64) * current_rate
            - self.exp_helper(old_time.wrapping_sub(self.start_time) as f64)
                * (-1.0 * self.lambda * current_time.wrapping_sub(old_time) as f64).exp()
                * old_rate)
            / self.exp_helper(current_time.wrapping_sub(old_time) as f64)
    }

    /// addIncrement(increment, time): a first increment no later than the
    /// start counts at startTime + 1; a later one before the previous
    /// increment counts at the previous one's time.
    pub fn add_increment(&mut self, increment: f64, time: i64) {
        let mut time = time;
        if self.waiting_for_first_increment {
            if time <= self.start_time {
                time = self.start_time.wrapping_add(1);
            }
            self.rate = increment / self.exp_helper(time.wrapping_sub(self.start_time) as f64);
            self.waiting_for_first_increment = false;
        } else {
            if time < self.last_time {
                time = self.last_time;
            }
            self.rate += (increment - self.exp_helper(time.wrapping_sub(self.last_time) as f64) * self.rate)
                / self.exp_helper(time.wrapping_sub(self.start_time) as f64);
        }
        self.last_time = time;
    }

    /// (1 - exp(-lambda * time)) / lambda, computed stably for small
    /// lambda * time (time itself when lambda is 0).
    fn exp_helper(&self, time: f64) -> f64 {
        let lambda_time = self.lambda * time;
        if lambda_time >= 1.0e-2 {
            (1.0 - (-1.0 * lambda_time).exp()) / self.lambda
        } else if lambda_time >= 1.0e-10 {
            -1.0 * (-1.0 * lambda_time).exp_m1() / self.lambda
        } else {
            time * (1.0 - 0.5 * lambda_time)
        }
    }

    /// getHalfLife(): ln 2 / lambda (infinite for lambda 0).
    pub fn get_half_life(&self) -> f64 {
        2.0f64.ln() / self.lambda
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `_all.primaries` of GET /zz-st/_stats on Elasticsearch 9.6.0 (one
    /// shard, one document), as the node wrote it.
    const CAPTURED_PRIMARIES: &str = concat!(
        r#"{"docs":{"count":1,"deleted":0,"total_size_in_bytes":5740},"shard_stats":{"total_count":1},"#,
        r#""store":{"size_in_bytes":5967,"total_data_set_size_in_bytes":5967,"reserved_in_bytes":0},"#,
        r#""indexing":{"index_total":1,"index_time_in_millis":0,"index_current":0,"index_failed":0,"#,
        r#""index_failed_due_to_version_conflict":0,"delete_total":0,"delete_time_in_millis":0,"#,
        r#""delete_current":0,"noop_update_total":0,"is_throttled":false,"throttle_time_in_millis":0,"#,
        r#""write_load":0.0027858925883191476,"recent_write_load":0.0027857235840353313,"#,
        r#""peak_write_load":0.0027857235840353313},"#,
        r#""get":{"total":0,"time_in_millis":0,"exists_total":0,"exists_time_in_millis":0,"#,
        r#""missing_total":0,"missing_time_in_millis":0,"current":0},"#,
        r#""search":{"open_contexts":0,"query_total":0,"query_time_in_millis":0,"query_current":0,"#,
        r#""query_failure":0,"fetch_total":0,"fetch_time_in_millis":0,"fetch_current":0,"fetch_failure":0,"#,
        r#""scroll_total":0,"scroll_time_in_millis":0,"scroll_current":0,"suggest_total":0,"#,
        r#""suggest_time_in_millis":0,"suggest_current":0,"recent_search_load":0.0},"#,
        r#""merges":{"current":0,"current_docs":0,"current_size_in_bytes":0,"total":0,"#,
        r#""total_time_in_millis":0,"total_docs":0,"total_size_in_bytes":0,"#,
        r#""total_stopped_time_in_millis":0,"total_throttled_time_in_millis":0,"#,
        r#""total_auto_throttle_in_bytes":5242880},"#,
        r#""refresh":{"total":3,"total_time_in_millis":107,"external_total":3,"#,
        r#""external_total_time_in_millis":107,"listeners":0},"#,
        r#""flush":{"total":0,"periodic":0,"total_time_in_millis":0,"#,
        r#""total_time_excluding_waiting_on_lock_in_millis":0},"#,
        r#""warmer":{"current":0,"total":2,"total_time_in_millis":0},"#,
        r#""query_cache":{"memory_size_in_bytes":0,"total_count":0,"hit_count":0,"miss_count":0,"#,
        r#""cache_size":0,"cache_count":0,"evictions":0},"#,
        r#""fielddata":{"memory_size_in_bytes":0,"evictions":0,"global_ordinals":{"build_time_in_millis":0}},"#,
        r#""completion":{"size_in_bytes":0},"#,
        r#""segments":{"count":1,"memory_in_bytes":0,"terms_memory_in_bytes":0,"#,
        r#""stored_fields_memory_in_bytes":0,"term_vectors_memory_in_bytes":0,"norms_memory_in_bytes":0,"#,
        r#""points_memory_in_bytes":0,"doc_values_memory_in_bytes":0,"index_writer_memory_in_bytes":0,"#,
        r#""version_map_memory_in_bytes":0,"fixed_bit_set_memory_in_bytes":0,"#,
        r#""max_unsafe_auto_id_timestamp":-1,"file_sizes":{}},"#,
        r#""translog":{"operations":1,"size_in_bytes":115,"uncommitted_operations":1,"#,
        r#""uncommitted_size_in_bytes":115,"earliest_last_modified_age":44},"#,
        r#""request_cache":{"memory_size_in_bytes":0,"evictions":0,"hit_count":0,"miss_count":0},"#,
        r#""recovery":{"current_as_source":0,"current_as_source_queued":0,"current_as_target":0,"#,
        r#""current_as_target_queued":0,"current_from_store":0,"current_from_store_queued":0,"#,
        r#""throttle_time_in_millis":0},"#,
        r#""bulk":{"total_operations":1,"total_time_in_millis":60,"total_size_in_bytes":13,"#,
        r#""avg_time_in_millis":6,"avg_size_in_bytes":1},"#,
        r#""dense_vector":{"value_count":0,"off_heap":{"total_size_bytes":0,"total_veb_size_bytes":0,"#,
        r#""total_vec_size_bytes":0,"total_veq_size_bytes":0,"total_vex_size_bytes":0,"#,
        r#""total_cenivf_size_bytes":0,"total_clivf_size_bytes":0}},"#,
        r#""sparse_vector":{"value_count":0}}"#,
    );

    fn render(stats: &CommonStats, params: &StatsParams) -> String {
        let mut b = XContentBuilder::new(params.human);
        b.start_object(None);
        stats.to_xcontent(&mut b, params);
        b.end_object();
        b.into_string()
    }

    /// The captured shard's stats: write_load is rendered from two longs,
    /// so they are chosen to divide to exactly the captured double
    /// (x = m * 2^-61 for an x in [2^-9, 2^-8)).
    fn captured_shard() -> CommonStats {
        let write_load = 0.0027858925883191476f64;
        let active = 1i64 << 61;
        let execution = (write_load * active as f64) as i64;
        assert_eq!(execution as f64 / active as f64, write_load);
        let mut stats = CommonStats::new(&CommonStatsFlags::shard_level());
        stats.docs = Some(DocsStats { count: 1, deleted: 0, total_size_in_bytes: 5740 });
        stats.shards = Some(ShardCountStats { total_count: 1 });
        stats.store =
            Some(StoreStats { size_in_bytes: 5967, total_data_set_size_in_bytes: 5967, reserved_size_in_bytes: 0 });
        stats.indexing = Some(IndexingStats {
            total: IndexingStatsTotals {
                index_count: 1,
                total_indexing_execution_time_since_shard_started_in_nanos: execution,
                total_active_time_in_nanos: active,
                recent_indexing_load: 0.0027857235840353313,
                peak_indexing_load: 0.0027857235840353313,
                ..Default::default()
            },
        });
        stats.merge = Some(MergeStats { total_bytes_per_sec_auto_throttle: 5242880, ..Default::default() });
        stats.refresh = Some(RefreshStats {
            total: 3,
            total_time_in_millis: 107,
            external_total: 3,
            external_total_time_in_millis: 107,
            listeners: 0,
        });
        stats.warmer = Some(WarmerStats { current: 0, total: 2, total_time_in_millis: 0 });
        let mut segments = SegmentsStats::default();
        segments.add_count(1);
        segments.update_max_unsafe_auto_id_timestamp(-1);
        stats.segments = Some(segments);
        stats.translog = Some(TranslogStats::new(1, 115, 1, 115, 44).unwrap());
        stats.bulk = Some(BulkStats {
            total_operations: 1,
            total_time_in_millis: 60,
            total_size_in_bytes: 13,
            avg_time_in_millis: 6,
            avg_size_in_bytes: 1,
        });
        stats
    }

    #[test]
    fn renders_the_captured_primaries_byte_for_byte() {
        // IndicesStatsResponse turns include_off_heap on for `_all`
        let params = StatsParams { include_off_heap: true, ..Default::default() };
        let shard = captured_shard();
        assert_eq!(render(&shard, &params), CAPTURED_PRIMARIES);
        // the primaries section is the shard added into empty stats
        let mut primaries = CommonStats::default();
        primaries.add(&shard);
        assert_eq!(render(&primaries, &params), CAPTURED_PRIMARIES);
    }

    #[test]
    fn human_readable_fields_come_first() {
        let params = StatsParams { human: true, ..Default::default() };
        let mut b = XContentBuilder::new(true);
        b.start_object(None);
        GetStats { exists_count: 2, exists_time_in_millis: 1000, missing_time_in_millis: 500, ..Default::default() }
            .to_xcontent(&mut b, &params);
        DocsStats { count: 1, deleted: 0, total_size_in_bytes: 5740 }.to_xcontent(&mut b, &params);
        RecoveryStats { throttle_time_in_nanos: 2_500_000, ..Default::default() }.to_xcontent(&mut b, &params);
        b.end_object();
        assert_eq!(
            b.into_string(),
            concat!(
                r#"{"get":{"total":2,"getTime":"1.5s","time_in_millis":1500,"exists_total":2,"#,
                r#""exists_time":"1s","exists_time_in_millis":1000,"missing_total":0,"#,
                r#""missing_time":"500ms","missing_time_in_millis":500,"current":0},"#,
                r#""docs":{"count":1,"deleted":0,"total_size":"5.6kb","total_size_in_bytes":5740},"#,
                r#""recovery":{"current_as_source":0,"current_as_source_queued":0,"current_as_target":0,"#,
                r#""current_as_target_queued":0,"current_from_store":0,"current_from_store_queued":0,"#,
                r#""throttle_time":"2.5ms","throttle_time_in_millis":2}}"#,
            )
        );
        // the merge auto-throttle rate shows its readable form only with ?human
        let merges = MergeStats { total_bytes_per_sec_auto_throttle: 5242880, ..Default::default() };
        let mut b = XContentBuilder::new(true);
        b.start_object(None);
        merges.to_xcontent(&mut b, &params);
        b.end_object();
        assert!(b.as_str().ends_with(r#""total_auto_throttle":"5mb","total_auto_throttle_in_bytes":5242880}}"#));
    }

    #[test]
    fn docs_store_get_add() {
        let mut docs = DocsStats { count: 1, deleted: 2, total_size_in_bytes: -1 };
        docs.add(&DocsStats { count: 3, deleted: 4, total_size_in_bytes: 10 });
        assert_eq!(docs, DocsStats { count: 4, deleted: 6, total_size_in_bytes: 10 });
        docs.add(&DocsStats { count: 0, deleted: 0, total_size_in_bytes: -1 });
        assert_eq!(docs.total_size_in_bytes, 10);

        let mut store = StoreStats { size_in_bytes: 1, total_data_set_size_in_bytes: 2, reserved_size_in_bytes: -1 };
        store.add(&StoreStats { size_in_bytes: 1, total_data_set_size_in_bytes: 2, reserved_size_in_bytes: 5 });
        assert_eq!(store, StoreStats { size_in_bytes: 2, total_data_set_size_in_bytes: 4, reserved_size_in_bytes: 5 });
        store.add(&StoreStats { reserved_size_in_bytes: -1, ..Default::default() });
        assert_eq!(store.reserved_size_in_bytes, 5);

        // current is added twice
        let mut get = GetStats::default();
        get.add(&GetStats { exists_count: 1, current: 3, ..Default::default() });
        assert_eq!(get.current, 6);
        assert_eq!(get.exists_count, 1);
    }

    #[test]
    fn indexing_write_loads_are_weighted_by_active_time() {
        let mut a = IndexingStatsTotals {
            total_indexing_execution_time_since_shard_started_in_nanos: 50,
            total_active_time_in_nanos: 100,
            recent_indexing_load: 0.5,
            peak_indexing_load: 1.0,
            ..Default::default()
        };
        let b = IndexingStatsTotals {
            total_indexing_execution_time_since_shard_started_in_nanos: 30,
            total_active_time_in_nanos: 300,
            recent_indexing_load: 0.1,
            peak_indexing_load: 0.2,
            is_throttled: true,
            ..Default::default()
        };
        a.add(&b);
        assert_eq!(a.total_active_time_in_nanos, 400);
        assert_eq!(a.recent_indexing_load, 0.5 + (0.1f64 - 0.5) * 300.0 / 400.0);
        assert_eq!(a.peak_indexing_load, 1.0 + (0.2f64 - 1.0) * 300.0 / 400.0);
        assert!((a.recent_write_load() - 0.2).abs() < 1e-15);
        assert!((a.peak_write_load() - 0.4).abs() < 1e-15);
        assert_eq!(a.write_load(), 80.0 / 400.0);
        assert!(a.is_throttled);
        a.add(&IndexingStatsTotals::default());
        assert!(a.is_throttled);

        // no active time: the stored loads stay as they are
        let mut c = IndexingStatsTotals { recent_indexing_load: 0.7, ..Default::default() };
        c.add(&IndexingStatsTotals { recent_indexing_load: 0.9, ..Default::default() });
        assert_eq!(c.recent_indexing_load, 0.7);
        assert_eq!(c.write_load(), 0.0);

        // a first shard added into zeros keeps (x * w) / w
        let mut d = IndexingStats::default();
        d.add(&IndexingStats { total: b.clone() });
        assert_eq!(d.total.recent_indexing_load, 0.1 * 300.0 / 300.0);
    }

    #[test]
    fn merge_bulk_translog_add() {
        let mut merges = MergeStats::default();
        merges.add_merges(1, 2, 3, 4, 1, 1, 1, 0, 0, 5.0);
        assert_eq!(merges.total_bytes_per_sec_auto_throttle, 5 * 1024 * 1024);
        merges.add(&MergeStats { total_bytes_per_sec_auto_throttle: i64::MAX, current: 2, ..Default::default() });
        assert_eq!(merges.total_bytes_per_sec_auto_throttle, i64::MAX);
        assert_eq!(merges.current, 3);
        merges.add_merges(0, 0, 0, 0, 0, 0, 0, 0, 0, 1.0);
        assert_eq!(merges.total_bytes_per_sec_auto_throttle, i64::MAX);
        let mut totals = MergeStats::default();
        totals.add_totals(&MergeStats { current: 7, total: 1, ..Default::default() });
        assert_eq!((totals.current, totals.total), (0, 1));

        let mut bulk = BulkStats::default();
        bulk.add(&BulkStats { total_operations: 1, avg_time_in_millis: 6, avg_size_in_bytes: 1, ..Default::default() });
        bulk.add(&BulkStats { total_operations: 2, avg_time_in_millis: 10, avg_size_in_bytes: 4, ..Default::default() });
        // (6*1 + 10*2) / 3 = 8 (26/3 truncated); (1*1 + 4*2) / 3 = 3
        assert_eq!((bulk.total_operations, bulk.avg_time_in_millis, bulk.avg_size_in_bytes), (3, 8, 3));

        let mut translog = TranslogStats::default();
        translog.add(&TranslogStats::new(1, 10, 1, 10, 44).unwrap());
        assert_eq!(translog.earliest_last_modified_age, 44);
        translog.add(&TranslogStats::new(2, 20, 0, 0, 30).unwrap());
        translog.add(&TranslogStats::new(0, 0, 0, 0, 0).unwrap());
        assert_eq!(translog.earliest_last_modified_age, 0);
        assert_eq!((translog.number_of_operations, translog.translog_size_in_bytes), (3, 30));
        assert!(TranslogStats::new(-1, 0, 0, 0, 0).is_err());
    }

    #[test]
    fn common_stats_add_starts_missing_sections_from_empty() {
        let mut total = CommonStats::default();
        let shard = captured_shard();
        total.add(&shard);
        total.add(&shard);
        assert_eq!(total.docs.as_ref().unwrap().count, 2);
        assert_eq!(total.shards.as_ref().unwrap().total_count, 2);
        assert_eq!(total.segments.as_ref().unwrap().max_unsafe_auto_id_timestamp, -1);
        assert_eq!(total.translog.as_ref().unwrap().earliest_last_modified_age, 44);
        assert!(total.node_mappings.is_none());
        // a section only one side has
        let mut other = CommonStats::default();
        other.add(&CommonStats {
            node_mappings: Some(NodeMappingStats { total_count: 1, ..Default::default() }),
            ..Default::default()
        });
        assert_eq!(other.node_mappings.unwrap().total_count, 1);
        assert!(other.docs.is_none());
        assert_eq!(CommonStats::new(&CommonStatsFlags::none()), CommonStats::default());
    }

    #[test]
    fn flags() {
        assert_eq!(Flag::ALL.len(), 21);
        assert_eq!(Flag::RequestCache.index(), 15);
        assert_eq!(Flag::Shards.rest_name(), "shard_stats");
        assert_eq!(Flag::from_rest_name("fielddata"), Some(Flag::FieldData));
        let shard_level = CommonStatsFlags::shard_level();
        assert!(!shard_level.is_set(Flag::Mappings));
        assert!(shard_level.is_set(Flag::Docs));
        let mut flags = CommonStatsFlags::from_flags(&[Flag::Docs, Flag::Mappings, Flag::Store]);
        assert_eq!(flags.get_flags(), vec![Flag::Store, Flag::Docs, Flag::Mappings]);
        assert_eq!(flags.filtered_to_shard_level().get_flags(), vec![Flag::Store, Flag::Docs]);
        flags.set(Flag::Store, false);
        assert_eq!(flags.get_flags(), vec![Flag::Docs, Flag::Mappings]);
        assert_eq!(CommonStatsFlags::from_flags(&[]), CommonStatsFlags::all());
        assert!(!CommonStatsFlags::none().any_set());
    }

    #[test]
    fn hash_maps_iterate_in_java_order() {
        // hashCode: "a" 97, "b" 98, "e" 101, "q" 113
        let keys = |m: &JavaHashMap<i64>| m.keys().map(str::to_string).collect::<Vec<_>>();
        // 16 buckets: a(1) b(2) e(5)
        let m = JavaHashMap::from_puts([("a".to_string(), 1), ("e".to_string(), 2), ("b".to_string(), 3)]);
        assert_eq!(keys(&m), ["a", "b", "e"]);
        // expected size 1: 2 buckets, grown to 4: a and e share bucket 1
        let mut m = JavaHashMap::with_expected_size(1);
        for k in ["a", "e", "b"] {
            m.put(k, 0);
        }
        assert_eq!(keys(&m), ["a", "e", "b"]);
        // merge puts a new key at the head of its bucket, put at the tail
        let mut merged = JavaHashMap::new();
        merged.merge("a", 1, i64::wrapping_add);
        merged.merge("q", 1, i64::wrapping_add);
        merged.merge("a", 5, i64::wrapping_add);
        assert_eq!(keys(&merged), ["q", "a"]);
        assert_eq!(merged.get("a"), Some(&6));
        let put = JavaHashMap::from_puts([("a".to_string(), 1), ("q".to_string(), 1)]);
        assert_eq!(keys(&put), ["a", "q"]);
        // Map.equals ignores the order
        assert_eq!(put, JavaHashMap::from_puts([("q".to_string(), 1), ("a".to_string(), 1)]));
    }

    #[test]
    fn search_groups_and_field_memory_add() {
        let group = |q: i64| SearchStatsTotals { query_count: q, ..Default::default() };
        let shard1 = SearchStats {
            total: group(3),
            open_contexts: 1,
            group_stats: Some(JavaHashMap::from_puts([("b".to_string(), group(1)), ("a".to_string(), group(2))])),
        };
        let shard2 = SearchStats {
            total: group(4),
            open_contexts: 0,
            group_stats: Some(JavaHashMap::from_puts([("e".to_string(), group(5)), ("a".to_string(), group(1))])),
        };
        let mut total = SearchStats::default();
        total.add(&shard1);
        total.add(&shard2);
        assert_eq!(total.total.query_count, 7);
        assert_eq!(total.open_contexts, 1);
        let groups = total.group_stats.as_ref().unwrap();
        // newMapWithExpectedSize(2): 4 buckets (threshold 3, not passed by
        // the third key): a and e share bucket 1, b is in bucket 2; with 16
        // buckets the order would be a, b, e
        let order: Vec<(&str, i64)> = groups.iter().map(|(k, v)| (k, v.query_count)).collect();
        assert_eq!(order, [("a", 3), ("e", 5), ("b", 1)]);
        let mut b = XContentBuilder::new(false);
        b.start_object(None);
        total.to_xcontent(&mut b, &StatsParams::default());
        b.end_object();
        assert!(b.as_str().contains(r#""recent_search_load":0.0,"groups":{"a":{"query_total":3,"#));

        let mut fd = FieldDataStats::default();
        let shard_fd = |pairs: &[(&str, i64)]| FieldDataStats {
            memory_size: 10,
            fields: Some(FieldMemoryStats {
                stats: JavaHashMap::from_puts(pairs.iter().map(|(k, v)| (k.to_string(), *v))),
            }),
            global_ordinals_stats: FieldDataStatsGlobalOrdinalsStats {
                build_time_millis: 1,
                field_global_ordinals_stats: Some(SharedFieldOrdinalStats::new(JavaHashMap::from_puts(pairs.iter().map(
                    |(k, v)| (k.to_string(), FieldDataStatsGlobalOrdinalFieldStats { total_building_time: 1, value_count: *v }),
                )))),
            },
            ..Default::default()
        };
        fd.add(&shard_fd(&[("f1", 5), ("f2", 7)]));
        fd.add(&shard_fd(&[("f2", 3)]));
        assert_eq!(fd.memory_size, 20);
        let fields = fd.fields.as_ref().unwrap();
        assert_eq!((fields.get("f1"), fields.get("f2"), fields.get("nope")), (5, 10, 0));
        let ords = fd.global_ordinals_stats.field_global_ordinals_stats.as_ref().unwrap().snapshot();
        assert_eq!(
            ords.get("f2"),
            Some(&FieldDataStatsGlobalOrdinalFieldStats { total_building_time: 2, value_count: 7 })
        );
        assert_eq!(fd.global_ordinals_stats.build_time_millis, 2);
        // the first shard's map was adopted, not copied: the second
        // shard's merge shows in it too (GlobalOrdinalsStats.add)
        let first = shard_fd(&[("f1", 5)]);
        let mut total = FieldDataStats::default();
        total.add(&first);
        total.add(&shard_fd(&[("f1", 9), ("f3", 1)]));
        let shared = first.global_ordinals_stats.field_global_ordinals_stats.as_ref().unwrap().snapshot();
        assert_eq!(shared.get("f1").map(|v| (v.total_building_time, v.value_count)), Some((2, 9)));
        assert!(shared.get("f3").is_some());
        assert_eq!(first.global_ordinals_stats.build_time_millis, 1);
        // hashCode "f1" 3211, "f2" 3212: the per-field sizes are a copy of
        // the first shard's map (new HashMap<>(m): 4 buckets, f2 in 0, f1
        // in 3); the global ordinals map is that shard's own (16 buckets,
        // f1 in 11, f2 in 12)
        let mut b = XContentBuilder::new(false);
        b.start_object(None);
        fd.to_xcontent(&mut b, &StatsParams::default());
        b.end_object();
        assert_eq!(
            b.into_string(),
            concat!(
                r#"{"fielddata":{"memory_size_in_bytes":20,"evictions":0,"fields":{"f2":{"memory_size_in_bytes":10},"#,
                r#""f1":{"memory_size_in_bytes":5}},"global_ordinals":{"build_time_in_millis":2,"fields":{"#,
                r#""f1":{"build_time_in_millis":1,"shard_max_value_count":5},"#,
                r#""f2":{"build_time_in_millis":2,"shard_max_value_count":7}}}}}"#,
            )
        );
    }

    #[test]
    fn segment_file_sizes() {
        let file =
            |ext: &str, size: i64| SegmentsStatsFileStats { ext: ext.to_string(), total: size, count: 1, min: size, max: size };
        let mut segments = SegmentsStats::default();
        segments.add_files(&JavaHashMap::from_puts([
            ("si".to_string(), file("si", 40)),
            ("zzz".to_string(), file("zzz", 3)),
        ]));
        segments.add_files(&JavaHashMap::from_puts([("si".to_string(), file("si", 61))]));
        let mut b = XContentBuilder::new(false);
        b.start_object(None);
        segments.to_xcontent(&mut b, &StatsParams::default());
        b.end_object();
        let out = b.into_string();
        assert!(out.contains(concat!(
            r#""max_unsafe_auto_id_timestamp":-9223372036854775808,"file_sizes":{"#,
            r#""si":{"description":"Segment Info","size_in_bytes":101,"min_size_in_bytes":40,"#,
            r#""max_size_in_bytes":61,"average_size_in_bytes":51,"count":2},"#,
            r#""others":{"description":"Others","size_in_bytes":3,"min_size_in_bytes":3,"#,
            r#""max_size_in_bytes":3,"average_size_in_bytes":3,"count":1}}}"#,
        )));
        segments.clear_files();
        assert!(segments.files.is_empty());
    }

    #[test]
    fn dense_vector_off_heap() {
        let sizes =
            |pairs: &[(&str, i64)]| pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect::<BTreeMap<_, _>>();
        let mut dv = DenseVectorStats::default();
        dv.add(&DenseVectorStats {
            value_count: 2,
            off_heap_stats: Some(BTreeMap::from([("v".to_string(), sizes(&[("vec", 100), ("vex", 10)]))])),
            calibration_stats: None,
        });
        dv.add(&DenseVectorStats {
            value_count: 1,
            off_heap_stats: Some(BTreeMap::from([
                ("v".to_string(), sizes(&[("vec", 50)])),
                ("e".to_string(), BTreeMap::new()),
            ])),
            calibration_stats: None,
        });
        assert_eq!(dv.value_count, 3);
        let render = |params: StatsParams| {
            let mut b = XContentBuilder::new(false);
            b.start_object(None);
            dv.to_xcontent(&mut b, &params);
            b.end_object();
            b.into_string()
        };
        assert_eq!(render(StatsParams::default()), r#"{"dense_vector":{"value_count":3}}"#);
        assert_eq!(
            render(StatsParams { include_off_heap: true, include_per_field_stats: true, ..Default::default() }),
            concat!(
                r#"{"dense_vector":{"value_count":3,"off_heap":{"total_size_bytes":160,"total_veb_size_bytes":0,"#,
                r#""total_vec_size_bytes":150,"total_veq_size_bytes":0,"total_vex_size_bytes":10,"#,
                r#""total_cenivf_size_bytes":0,"total_clivf_size_bytes":0,"#,
                r#""fielddata":{"v":{"vec_size_bytes":150,"vex_size_bytes":10}}}}}"#,
            )
        );
    }

    #[test]
    fn calibration_entries_merge_by_parameters() {
        let calibrated = SegmentCalibrationParameters::Osq {
            encoding: Some(QuantEncoding::OneBit4BitQuery),
            precondition: true,
            oversample: 3.0,
        };
        let entry = |p: SegmentCalibrationParameters, n: i64| DenseVectorStatsAutoCalibrationEntry {
            parameters: p,
            number_of_vectors: n,
            size_in_bytes: n * 10,
            number_of_segments: 1,
        };
        let field = |entries: Vec<DenseVectorStatsAutoCalibrationEntry>| DenseVectorStats {
            value_count: 0,
            off_heap_stats: Some(BTreeMap::from([("v".to_string(), BTreeMap::from([("cenivf".to_string(), 8)]))])),
            calibration_stats: Some(BTreeMap::from([("v".to_string(), entries)])),
        };
        let mut dv = DenseVectorStats::default();
        dv.add(&field(vec![entry(calibrated, 1), entry(SegmentCalibrationParameters::default(), 2)]));
        dv.add(&field(vec![entry(SegmentCalibrationParameters::default(), 3)]));
        let entries = &dv.calibration_stats.as_ref().unwrap()["v"];
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1].number_of_vectors, 5);
        assert_eq!(entries[1].number_of_segments, 2);
        let mut b = XContentBuilder::new(false);
        b.start_object(None);
        let params = StatsParams {
            include_off_heap: true,
            include_per_field_stats: true,
            include_auto_calibration: true,
            ..Default::default()
        };
        dv.to_xcontent(&mut b, &params);
        b.end_object();
        assert!(b.as_str().contains(concat!(
            r#""fielddata":{"v":{"cenivf_size_bytes":16,"auto_calibration":[{"calibrated":true,"type":"osq","#,
            r#""number_of_vectors":1,"size_in_bytes":10,"number_of_segments":1,"parameters":{"bits":1,"#,
            r#""query_bits":4,"precondition":true,"oversample":3.0}},{"calibrated":false,"type":"osq","#,
            r#""number_of_vectors":5,"size_in_bytes":50,"number_of_segments":2}]}}"#,
        )));
    }

    #[test]
    fn shard_stats_rendering() {
        let shard = ShardStats {
            shard_routing: ShardStatsRouting {
                state: "STARTED".to_string(),
                primary: true,
                current_node_id: Some("n1".to_string()),
                relocating_node_id: None,
            },
            common_stats: CommonStats { docs: Some(DocsStats::default()), ..Default::default() },
            commit_stats: Some(CommitStats {
                user_data: vec![("history_uuid".to_string(), "h".to_string())],
                generation: 3,
                id: "aWQ=".to_string(),
                num_docs: 1,
                num_leaves: 1,
            }),
            seq_no_stats: Some(SeqNoStats { max_seq_no: 0, local_checkpoint: 0, global_checkpoint: 0 }),
            retention_lease_stats: Some(RetentionLeaseStats {
                retention_leases: RetentionLeases {
                    primary_term: 1,
                    version: 2,
                    leases: vec![RetentionLease {
                        id: "peer_recovery/n1".to_string(),
                        retaining_sequence_number: 1,
                        timestamp: 5,
                        source: "peer recovery".to_string(),
                    }],
                },
            }),
            data_path: "/d".to_string(),
            state_path: "/s".to_string(),
            is_custom_data_path: false,
            is_search_idle: false,
            search_idle_time: 7,
        };
        let mut b = XContentBuilder::new(false);
        b.start_object(None);
        shard.to_xcontent(&mut b, &StatsParams::default());
        b.end_object();
        assert_eq!(
            b.into_string(),
            concat!(
                r#"{"routing":{"state":"STARTED","primary":true,"node":"n1","relocating_node":null},"#,
                r#""docs":{"count":0,"deleted":0,"total_size_in_bytes":0},"#,
                r#""commit":{"id":"aWQ=","generation":3,"user_data":{"history_uuid":"h"},"num_docs":1},"#,
                r#""seq_no":{"max_seq_no":0,"local_checkpoint":0,"global_checkpoint":0},"#,
                r#""retention_leases":{"primary_term":1,"version":2,"leases":[{"id":"peer_recovery/n1","#,
                r#""retaining_seq_no":1,"timestamp":5,"source":"peer recovery"}]},"#,
                r#""shard_path":{"state_path":"/s","data_path":"/d","is_custom_data_path":false},"#,
                r#""search_idle":false,"search_idle_time":7}"#,
            )
        );
    }

    #[test]
    fn ewmr_without_decay_is_a_plain_rate() {
        let mut r = ExponentiallyWeightedMovingRate::new(0.0, 0);
        assert_eq!(r.get_rate(5), 0.0);
        // E(0, t) = t: 5 / 10
        r.add_increment(5.0, 10);
        assert_eq!(r.get_rate(10), 0.5);
        // 0.5 + (5 - 10 * 0.5) / 20
        r.add_increment(5.0, 20);
        assert_eq!(r.rate, 0.5);
        // 20 * exp(0) * 0.5 / 40
        assert_eq!(r.get_rate(40), 0.25);
        assert_eq!(r.get_rate(15), 0.5);
        // (40 * 0.25 - 10 * exp(0) * 0.5) / 30
        assert_eq!(r.calculate_rate_since(40, 0.25, 10, 0.5), 5.0 / 30.0);
        assert_eq!(r.calculate_rate_since(10, 1.0, 20, 0.5), 0.0);
        // an old time before the start counts as the start
        assert_eq!(r.calculate_rate_since(40, 0.25, -5, 0.0), 0.25);
        // an increment before the last one counts at the last one's time
        r.add_increment(10.0, 15);
        assert_eq!(r.last_time, 20);
        assert_eq!(r.rate, 0.5 + (10.0 - 0.0 * 0.5) / 20.0);
        assert_eq!(r.get_half_life(), f64::INFINITY);
        assert!(ExponentiallyWeightedMovingRate::try_new(-1.0, 0).is_err());

        // a first increment at the start counts at start + 1
        let mut r = ExponentiallyWeightedMovingRate::new(0.0, 100);
        r.add_increment(3.0, 100);
        assert_eq!((r.last_time, r.rate), (101, 3.0));
    }

    #[test]
    fn ewmr_with_a_half_life() {
        let ln2 = std::f64::consts::LN_2;
        let lambda = ln2 / 10.0;
        let e = |t: f64| (1.0 - (-1.0 * (lambda * t)).exp()) / lambda;
        let mut r = ExponentiallyWeightedMovingRate::new(lambda, 0);
        // R(t1) = 10 / E(10), E(10) = (1 - 1/2) / lambda: 2 ln 2
        r.add_increment(10.0, 10);
        assert_eq!(r.rate, 10.0 / e(10.0));
        assert!((r.rate - 2.0 * ln2).abs() < 1e-14);
        // R(20) = E(10) exp(-10 lambda) R / E(20) = (2/3) ln 2
        let expected = e(10.0) * (-1.0 * lambda * 10.0).exp() * r.rate / e(20.0);
        assert_eq!(r.get_rate(20), expected);
        assert!((r.get_rate(20) - 2.0 / 3.0 * ln2).abs() < 1e-14);
        // a second increment one half-life later: R += (inc - E(10) R) / E(20)
        let before = r.rate;
        r.add_increment(10.0, 20);
        assert_eq!(r.rate, before + (10.0 - e(10.0) * before) / e(20.0));
        // only the second increment: (E(20) R - E(10) exp(-10 lambda) R10) / E(10)
        let since = r.calculate_rate_since(20, r.rate, 10, before);
        assert_eq!(since, (e(20.0) * r.rate - e(10.0) * (-1.0 * lambda * 10.0).exp() * before) / e(10.0));
        assert!((since - 10.0 / e(10.0)).abs() < 1e-12);
        assert!((r.get_half_life() - 10.0).abs() < 1e-12);

        // lambda * t in [1e-10, 1e-2): E = -expm1(-lambda t) / lambda
        let mut small = ExponentiallyWeightedMovingRate::new(1e-12, 0);
        small.add_increment(1.0, 1000);
        assert_eq!(small.rate, 1.0 / (-1.0 * (-1.0 * (1e-12 * 1000.0f64)).exp_m1() / 1e-12));
        // lambda * t below 1e-10: E = t (1 - lambda t / 2)
        let mut tiny = ExponentiallyWeightedMovingRate::new(1e-15, 0);
        tiny.add_increment(1.0, 1000);
        assert_eq!(tiny.rate, 1.0 / (1000.0 * (1.0 - 0.5 * (1e-15 * 1000.0))));
    }
}
