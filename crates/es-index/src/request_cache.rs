// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   indices/IndicesRequestCache.java (getOrCompute, clear, cleanCache, Key: its
//     equality and ramBytesUsed, the settings)
//   index/cache/request/ShardRequestCache.java (onHit, onMiss, onCached, onRemoval)
//   indices/IndicesService.java (IndexShardCacheEntity, cacheShardLevelResult: the
//     512-byte buffer a result is written to, CacheCleaner, clearIndexShardCache)
//   common/cache/Cache.java (the entries' weight, LRU eviction past the maximum)
//   common/io/stream/BytesStreamOutput.java, common/util/BigArrays.java,
//     common/bytes/BytesArray.java (what a written result weighs)
//
// The shard request cache: the node keeps each shard's query phase result
// for a request, keyed by the shard, the mapping and the reader it ran on,
// and the request; the same request on the same reader is answered from
// the cache. An entry dies with its reader (a refresh that changed the
// shard opens a new one), when the shard's cache is cleared, or when the
// cache grows past its size, least recently used first. Each shard counts
// its hits, misses, evictions and the memory of its entries.
//
// Elasticsearch holds a result as its transport serialization; here it is
// the result itself (an `Arc` the search code downcasts), and the weight
// counted for it is that of the buffer the serialization is written to: a
// 512-byte array, which a result of more than 512 bytes would grow
// (DIVERGENCES D-0066). The cache's maximum is 1% of the heap a node of
// this machine's memory would get; entries of closed readers are dropped
// at the next cache use after the cleaner's interval.

use std::any::Any;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use crate::stats::RequestCacheStats;

/// IndicesRequestCache.INDEX_CACHE_REQUEST_ENABLED_SETTING
pub const INDEX_REQUESTS_CACHE_ENABLE: &str = "index.requests.cache.enable";

/// IndicesService.INDICES_CACHE_CLEAN_INTERVAL_SETTING's default
pub const CLEAN_INTERVAL: Duration = Duration::from_secs(60);

/// Key.ramBytesUsed: the Key's shallow size (four references), the
/// IndexShardCacheEntity's (one), and the request key: a SHA-256 digest.
pub const KEY_RAM_BYTES_USED: i64 = 32 + 16 + 32;

/// cacheShardLevelResult's BytesStreamOutput(512): a result written to it
/// is a BytesArray over the 512-byte array (ramBytesUsed: the array's
/// length) while it fits.
pub const VALUE_RAM_BYTES_USED: i64 = 512;

/// ShardRequestCache: one shard's counters.
#[derive(Debug, Default)]
pub struct ShardRequestCache {
    total: AtomicI64,
    evictions: AtomicI64,
    hits: AtomicI64,
    misses: AtomicI64,
}

impl ShardRequestCache {
    pub fn stats(&self) -> RequestCacheStats {
        RequestCacheStats {
            memory_size: self.total.load(Ordering::Relaxed),
            evictions: self.evictions.load(Ordering::Relaxed),
            hit_count: self.hits.load(Ordering::Relaxed),
            miss_count: self.misses.load(Ordering::Relaxed),
        }
    }

    fn on_removal(&self, weight: i64, evicted: bool) {
        if evicted {
            self.evictions.fetch_add(1, Ordering::Relaxed);
        }
        self.total.fetch_sub(weight, Ordering::Relaxed);
    }
}

/// What identifies a reader or a mapping: the object a reader keeps alive
/// (its view of the shard) or the mapping, compared by address while it
/// lives.
pub type Identity = Arc<dyn Any + Send + Sync>;

struct Entry {
    shard: Weak<ShardRequestCache>,
    mapping: Weak<dyn Any + Send + Sync>,
    reader: Weak<dyn Any + Send + Sync>,
    request: String,
    value: Arc<dyn Any + Send + Sync>,
    weight: i64,
    last_access: u64,
}

impl Entry {
    fn is(&self, shard: &Arc<ShardRequestCache>, mapping: &Identity, reader: &Identity, request: &str) -> bool {
        std::ptr::addr_eq(self.shard.as_ptr(), Arc::as_ptr(shard))
            && std::ptr::addr_eq(self.mapping.as_ptr(), Arc::as_ptr(mapping))
            && std::ptr::addr_eq(self.reader.as_ptr(), Arc::as_ptr(reader))
            && self.request == request
    }

    /// a shard gone or a reader closed: the cleaner removes the entry
    fn is_closed(&self) -> bool {
        self.shard.strong_count() == 0 || self.reader.strong_count() == 0
    }
}

struct State {
    entries: Vec<Entry>,
    weight: i64,
    tick: u64,
    last_clean: Instant,
}

/// IndicesRequestCache: the node's cache, over every shard.
pub struct IndicesRequestCache {
    max_weight: i64,
    state: Mutex<State>,
}

impl std::fmt::Debug for IndicesRequestCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IndicesRequestCache").field("max_weight", &self.max_weight).finish()
    }
}

/// JvmErgonomics' heap for a node with every role: half the machine's
/// memory, at most 31 GB.
pub fn default_heap(total_memory: i64) -> i64 {
    (total_memory / 2).clamp(0, 31 << 30)
}

impl IndicesRequestCache {
    /// INDICES_CACHE_QUERY_SIZE's default: 1% of the heap
    pub fn new(heap: i64) -> IndicesRequestCache {
        Self::with_max_weight((heap as f64 * 0.01) as i64)
    }

    pub fn with_max_weight(max_weight: i64) -> IndicesRequestCache {
        IndicesRequestCache {
            max_weight,
            state: Mutex::new(State { entries: Vec::new(), weight: 0, tick: 0, last_clean: Instant::now() }),
        }
    }

    /// getOrCompute: the cached result of `request` on the shard's reader
    /// and mapping (a hit), or `load`'s, cached (a miss). A load that
    /// fails counts neither and caches nothing.
    pub fn get_or_compute<E>(
        &self,
        shard: &Arc<ShardRequestCache>,
        mapping: &Identity,
        reader: &Identity,
        request: &str,
        load: impl FnOnce() -> Result<Arc<dyn Any + Send + Sync>, E>,
    ) -> Result<Arc<dyn Any + Send + Sync>, E> {
        {
            let mut state = self.state.lock().unwrap();
            self.maybe_clean(&mut state);
            state.tick += 1;
            let tick = state.tick;
            if let Some(e) = state.entries.iter_mut().find(|e| e.is(shard, mapping, reader, request)) {
                e.last_access = tick;
                shard.hits.fetch_add(1, Ordering::Relaxed);
                return Ok(e.value.clone());
            }
        }
        let value = load()?;
        let mut state = self.state.lock().unwrap();
        state.tick += 1;
        let tick = state.tick;
        if !state.entries.iter().any(|e| e.is(shard, mapping, reader, request)) {
            // Loader.load: onCached, then the cache's eviction
            let weight = KEY_RAM_BYTES_USED + VALUE_RAM_BYTES_USED;
            shard.total.fetch_add(weight, Ordering::Relaxed);
            state.weight += weight;
            state.entries.push(Entry {
                shard: Arc::downgrade(shard),
                mapping: Arc::downgrade(mapping),
                reader: Arc::downgrade(reader),
                request: request.to_string(),
                value: value.clone(),
                weight,
                last_access: tick,
            });
            self.evict(&mut state);
        }
        shard.misses.fetch_add(1, Ordering::Relaxed);
        Ok(value)
    }

    /// Cache.evict: the least recently used entries go while the cache
    /// weighs more than its maximum
    fn evict(&self, state: &mut State) {
        while state.weight > self.max_weight && !state.entries.is_empty() {
            let (i, _) = state.entries.iter().enumerate().min_by_key(|(_, e)| e.last_access).expect("not empty");
            let e = state.entries.swap_remove(i);
            state.weight -= e.weight;
            if let Some(shard) = e.shard.upgrade() {
                shard.on_removal(e.weight, true);
            }
        }
    }

    /// CacheCleaner: every interval, the entries of closed readers (and
    /// shards) are invalidated
    fn maybe_clean(&self, state: &mut State) {
        if state.last_clean.elapsed() >= CLEAN_INTERVAL {
            state.last_clean = Instant::now();
            Self::remove_where(state, |e| e.is_closed());
        }
    }

    fn remove_where(state: &mut State, pred: impl Fn(&Entry) -> bool) {
        let mut removed = 0;
        state.entries.retain(|e| {
            if pred(e) {
                if let Some(shard) = e.shard.upgrade() {
                    shard.on_removal(e.weight, false);
                }
                removed += e.weight;
                false
            } else {
                true
            }
        });
        state.weight -= removed;
    }

    /// clear(IndexShardCacheEntity), then cleanCache: the shard's entries
    /// invalidated, and those of every closed reader
    pub fn clear(&self, shard: &Arc<ShardRequestCache>) {
        let mut state = self.state.lock().unwrap();
        Self::remove_where(&mut state, |e| std::ptr::addr_eq(e.shard.as_ptr(), Arc::as_ptr(shard)) || e.is_closed());
    }

    /// The number of entries (IndicesRequestCache.count)
    pub fn count(&self) -> usize {
        self.state.lock().unwrap().entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(n: i32) -> Result<Arc<dyn Any + Send + Sync>, ()> {
        Ok(Arc::new(n))
    }

    #[test]
    fn hits_misses_and_memory() {
        let cache = IndicesRequestCache::with_max_weight(i64::MAX);
        let shard = Arc::new(ShardRequestCache::default());
        let mapping: Identity = Arc::new(());
        let reader: Identity = Arc::new(1u8);
        let v = cache.get_or_compute(&shard, &mapping, &reader, "a", || value(1)).unwrap();
        assert_eq!(v.downcast_ref::<i32>(), Some(&1));
        let v = cache.get_or_compute(&shard, &mapping, &reader, "a", || value(2)).unwrap();
        assert_eq!(v.downcast_ref::<i32>(), Some(&1));
        let stats = shard.stats();
        assert_eq!((stats.hit_count, stats.miss_count, stats.memory_size), (1, 1, 592));
        // another reader: a miss
        let reader2: Identity = Arc::new(2u8);
        cache.get_or_compute(&shard, &mapping, &reader2, "a", || value(3)).unwrap();
        assert_eq!(shard.stats().miss_count, 2);
        // a failed load counts nothing
        assert!(cache.get_or_compute(&shard, &mapping, &reader2, "b", || Err::<Arc<dyn Any + Send + Sync>, ()>(())).is_err());
        assert_eq!(shard.stats().miss_count, 2);
        drop(reader);
        cache.clear(&Arc::new(ShardRequestCache::default()));
        // the closed reader's entry went with the clean-up
        assert_eq!((cache.count(), shard.stats().memory_size), (1, 592));
        cache.clear(&shard);
        assert_eq!((cache.count(), shard.stats().memory_size, shard.stats().evictions), (0, 0, 0));
    }

    #[test]
    fn evicts_the_least_recently_used() {
        let cache = IndicesRequestCache::with_max_weight(2 * 592);
        let shard = Arc::new(ShardRequestCache::default());
        let mapping: Identity = Arc::new(());
        let reader: Identity = Arc::new(1u8);
        for r in ["a", "b", "a", "c"] {
            cache.get_or_compute(&shard, &mapping, &reader, r, || value(0)).unwrap();
        }
        let stats = shard.stats();
        assert_eq!((stats.hit_count, stats.miss_count, stats.evictions, stats.memory_size), (1, 3, 1, 2 * 592));
        // "b" went: asking again misses
        cache.get_or_compute(&shard, &mapping, &reader, "b", || value(0)).unwrap();
        assert_eq!(shard.stats().miss_count, 4);
    }
}
