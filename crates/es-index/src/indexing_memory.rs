// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   indices/IndexingMemoryController.java (the settings, the indexing
//     buffer's size, ShardsIndicesStatusChecker, checkIdle)
//   index/shard/IndexShard.java (writeIndexingBuffer,
//     getIndexBufferRAMBytesUsed, getWritingBytes)
//   index/engine/Engine.java (Index, Delete and NoOp estimatedSizeInBytes)
//   index/shard/ShardId.java (compareTo)
//   common/settings/Setting.java (parseByteSize)
//
// The node's indexing buffer: the heap the copies' buffered documents may
// take together. Every interval (and whenever the operations written since
// the last check reach 1/128 of the buffer) the controller adds up what
// each copy's buffer holds; past the buffer, it writes the largest share
// of the copies' buffers as segments, going round the copies by shard id
// from where it stopped last, and throttles their indexing while the
// buffers exceed one and a half times the buffer. The same check flushes
// the copies that have been inactive for the inactive time.
//
// JVM artifacts: Elasticsearch queues a copy's buffer write and runs it on
// an indexing thread, or on the refresh pool when the scheduled check
// found it; here the thread that runs the check writes it. A copy's
// refresh holds the copy, so no check sees bytes being written: a copy's
// writing bytes are 0.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::byte_size::parse_bytes_size_value;
use crate::errors::EsException;
use crate::indices::IndicesService;

pub const INDEX_BUFFER_SIZE: &str = "indices.memory.index_buffer_size";
pub const MIN_INDEX_BUFFER_SIZE: &str = "indices.memory.min_index_buffer_size";
pub const MAX_INDEX_BUFFER_SIZE: &str = "indices.memory.max_index_buffer_size";
pub const SHARD_INACTIVE_TIME: &str = "indices.memory.shard_inactive_time";
pub const SHARD_MEMORY_INTERVAL: &str = "indices.memory.interval";
pub const PAUSE_INDEXING_ON_THROTTLE: &str = "indices.pause.on.throttle";

/// The node settings the controller reads
pub const SETTINGS: [&str; 6] =
    [INDEX_BUFFER_SIZE, MIN_INDEX_BUFFER_SIZE, MAX_INDEX_BUFFER_SIZE, SHARD_INACTIVE_TIME, SHARD_MEMORY_INTERVAL, PAUSE_INDEXING_ON_THROTTLE];

/// The controller's settings, as the node starts with them
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    /// indexingBufferSize: the buffer in bytes
    pub indexing_buffer: i64,
    pub inactive_time: Duration,
    pub interval: Duration,
}

/// Setting.byteSizeSetting's parser (parseByteSize) with its bounds
fn bounded_bytes(text: &str, key: &str, min: i64) -> Result<i64, EsException> {
    let value = parse_bytes_size_value(text, key)?;
    if value.bytes < min {
        return Err(EsException::illegal_argument(format!("failed to parse value [{text}] for setting [{key}], must be >= [{min}]")));
    }
    Ok(value.bytes)
}

/// Setting.positiveTimeSetting's parser
fn positive_time(text: &str, key: &str) -> Result<Duration, EsException> {
    let millis = crate::settings::parse_time_value(text, key)?;
    if millis < 0 {
        return Err(EsException::illegal_argument(format!("failed to parse value [{text}] for setting [{key}], must be >= [0ms]")));
    }
    Ok(Duration::from_millis(millis as u64))
}

impl Config {
    /// The IndexingMemoryController constructor over the node settings
    /// `get` gives, against the heap `heap`: a buffer given as a share of
    /// the heap (or not given) stays within the minimum and the maximum.
    pub fn parse(get: &dyn Fn(&str) -> Option<String>, heap: i64) -> Result<Config, EsException> {
        let given = get(INDEX_BUFFER_SIZE);
        let mut indexing_buffer = crate::breaker::parse_memory_size(given.as_deref().unwrap_or("10%"), INDEX_BUFFER_SIZE, heap)?;
        let min = bounded_bytes(&get(MIN_INDEX_BUFFER_SIZE).unwrap_or_else(|| "48mb".into()), MIN_INDEX_BUFFER_SIZE, 0)?;
        let max = bounded_bytes(&get(MAX_INDEX_BUFFER_SIZE).unwrap_or_else(|| "-1".into()), MAX_INDEX_BUFFER_SIZE, -1)?;
        if given.as_deref().is_none_or(|g| g.ends_with('%')) {
            if indexing_buffer < min {
                indexing_buffer = min;
            }
            if max != -1 && indexing_buffer > max {
                indexing_buffer = max;
            }
        }
        let inactive_time = positive_time(&get(SHARD_INACTIVE_TIME).unwrap_or_else(|| "5m".into()), SHARD_INACTIVE_TIME)?;
        let interval = positive_time(&get(SHARD_MEMORY_INTERVAL).unwrap_or_else(|| "5s".into()), SHARD_MEMORY_INTERVAL)?;
        if let Some(pause) = get(PAUSE_INDEXING_ON_THROTTLE) {
            if crate::settings::parse_bool_setting(&pause)? {
                return Err(EsException::not_supported(format!(
                    "[{PAUSE_INDEXING_ON_THROTTLE}] true, pausing indexing while it is throttled, is not supported yet"
                )));
            }
        }
        Ok(Config { indexing_buffer, inactive_time, interval })
    }
}

/// A copy, as ShardId orders them: by shard number, then index name, then
/// index uuid
#[derive(Debug, Clone, PartialEq, Eq)]
struct ShardKey {
    shard: u32,
    index: String,
    uuid: String,
}

/// String.compareTo: by UTF-16 code units
fn java_compare(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

impl ShardKey {
    /// ShardId.compareTo
    fn compare(&self, other: &ShardKey) -> std::cmp::Ordering {
        self.shard
            .cmp(&other.shard)
            .then_with(|| java_compare(&self.index, &other.index))
            .then_with(|| java_compare(&self.uuid, &other.uuid))
    }
}

/// What the checks keep between runs
#[derive(Debug, Default)]
struct RunState {
    /// lastShardId: the last copy whose buffer was written
    last_shard: Option<ShardKey>,
    /// the copies throttled
    throttled: Vec<ShardKey>,
}

/// IndexingMemoryController
#[derive(Debug)]
pub struct IndexingMemoryController {
    config: Config,
    /// bytesWrittenSinceCheck
    bytes_written_since_check: AtomicI64,
    /// runLock, with what the runs keep
    run: Mutex<RunState>,
}

static CONTROLLER: OnceLock<IndexingMemoryController> = OnceLock::new();

/// Make the node's controller with these settings (once, at start).
pub fn install(config: Config) -> &'static IndexingMemoryController {
    CONTROLLER.get_or_init(|| IndexingMemoryController::new(config))
}

/// The node's controller. A process that installed none (a unit test)
/// gets the defaults of a 1 TiB heap, whose buffer no test fills.
pub fn controller() -> &'static IndexingMemoryController {
    CONTROLLER.get_or_init(|| IndexingMemoryController::new(Config::parse(&|_| None, 1 << 40).expect("the defaults parse")))
}

/// Engine.Index.estimatedSizeInBytes: the id as UTF-16, the source and 12
pub fn estimated_index_bytes(id: &str, source: &[u8]) -> i64 {
    (id.encode_utf16().count() * 2 + source.len() + 12) as i64
}

/// Engine.Delete.estimatedSizeInBytes: the encoded id's bytes doubled,
/// and 20
pub fn estimated_delete_bytes(id: &str) -> i64 {
    (es_codec::uid::encode_id(id).len() * 2 + 20) as i64
}

impl IndexingMemoryController {
    pub fn new(config: Config) -> IndexingMemoryController {
        IndexingMemoryController { config, bytes_written_since_check: AtomicI64::new(0), run: Mutex::new(RunState::default()) }
    }

    /// indexingBufferSize
    pub fn indexing_buffer_size(&self) -> i64 {
        self.config.indexing_buffer
    }

    /// the interval between the scheduled checks
    pub fn interval(&self) -> Duration {
        self.config.interval
    }

    /// ShardsIndicesStatusChecker.bytesWritten, after a shard request's
    /// operations that succeeded (postIndex, postDelete): once the bytes
    /// since the last check reach 1/128 of the buffer, a check runs on this
    /// thread, unless one is running already. The buffers it picks are
    /// written here, on the indexing thread
    /// (writePendingIndexingBuffersOnIndexingThread).
    pub fn bytes_written(&self, bytes: i64, indices: &IndicesService) {
        if bytes <= 0 {
            return;
        }
        let threshold = self.config.indexing_buffer / 128;
        let mut total = self.bytes_written_since_check.fetch_add(bytes, Ordering::SeqCst) + bytes;
        while total > threshold {
            let Ok(mut state) = self.run.try_lock() else {
                break;
            };
            total = self.bytes_written_since_check.load(Ordering::SeqCst);
            if total > threshold {
                self.bytes_written_since_check.fetch_sub(total, Ordering::SeqCst);
                self.run_unlocked(&mut state, indices, true);
            }
            drop(state);
            total = self.bytes_written_since_check.load(Ordering::SeqCst);
        }
    }

    /// ShardsIndicesStatusChecker.run: the scheduled check
    pub fn run(&self, indices: &IndicesService) {
        let mut state = self.run.lock().unwrap();
        self.run_unlocked(&mut state, indices, false);
    }

    /// The copies whose buffers may be written (started, here: the open
    /// indices' copies this node holds), with what their buffers hold,
    /// after checkIdle has flushed those inactive long enough
    fn available(&self, indices: &IndicesService) -> Vec<(ShardKey, std::sync::Arc<crate::indices::IndexService>, i64)> {
        let mut out = Vec::new();
        for svc in indices.all() {
            if svc.is_closed() {
                continue;
            }
            for id in 0..svc.number_of_shards() {
                let Ok(mut shard) = svc.shard(id) else {
                    continue;
                };
                // checkIdle
                if let Err(e) = shard.flush_on_idle(self.config.inactive_time) {
                    eprintln!("[{}][{id}] failed to execute flush on idle: {e}", svc.name());
                }
                // getIndexBufferRAMBytesUsed less getShardWritingBytes (0)
                let bytes = shard.engine.index_buffer_ram_bytes_used();
                drop(shard);
                out.push((ShardKey { shard: id, index: svc.name().to_string(), uuid: svc.uuid().to_string() }, svc.clone(), bytes));
            }
        }
        out
    }

    /// ShardsIndicesStatusChecker.runUnlocked
    fn run_unlocked(&self, state: &mut RunState, indices: &IndicesService, on_indexing_thread: bool) {
        let shards = self.available(indices);
        let mut total_used: i64 = shards.iter().map(|(_, _, b)| (*b).max(0)).sum();
        let buffer = self.config.indexing_buffer;
        let do_throttle = total_used as f64 > 1.5 * buffer as f64;
        if total_used > buffer {
            let mut queue: Vec<&(ShardKey, std::sync::Arc<crate::indices::IndexService>, i64)> =
                shards.iter().filter(|(_, _, b)| *b > 0).collect();
            queue.sort_by(|a, b| a.0.compare(&b.0));
            // go on after the copy written last
            if let Some(last) = &state.last_shard {
                let next = queue.iter().take_while(|(k, _, _)| k.compare(last) != std::cmp::Ordering::Greater).count();
                queue.rotate_left(next);
            }
            for (key, svc, bytes) in queue {
                self.write_indexing_buffer(svc, key.shard, on_indexing_thread);
                total_used -= bytes;
                state.last_shard = Some(key.clone());
                if do_throttle && !state.throttled.contains(key) {
                    eprintln!("now throttling indexing for shard [[{}][{}]]: segment writing can't keep up", key.index, key.shard);
                    if let Ok(mut shard) = svc.shard(key.shard) {
                        shard.engine.activate_throttling();
                        state.throttled.push(key.clone());
                    }
                }
                if total_used <= buffer {
                    break;
                }
            }
        }
        if !do_throttle {
            for key in state.throttled.drain(..) {
                eprintln!("stop throttling indexing for shard [[{}][{}]]", key.index, key.shard);
                // a copy gone since is not throttled any more
                let Some(svc) = indices.get(&key.index).filter(|s| s.uuid() == key.uuid) else { continue };
                if let Ok(mut shard) = svc.shard(key.shard) {
                    shard.engine.deactivate_throttling();
                };
            }
        }
    }

    /// IndexShard.writeIndexingBuffer; on an indexing thread its time
    /// counts in the copy's indexing execution time
    /// (addWriteIndexBuffersToIndexThreadsTime)
    fn write_indexing_buffer(&self, svc: &crate::indices::IndexService, id: u32, on_indexing_thread: bool) {
        let Ok(mut shard) = svc.shard(id) else {
            return;
        };
        let started = Instant::now();
        // handleRefreshException: a failure is reported, the copy goes on
        if let Err(e) = shard.engine.write_indexing_buffer() {
            eprintln!("[{}][{id}] failed to write indexing buffer: {e}", svc.name());
        }
        if on_indexing_thread {
            shard.engine.metrics().indexing.write_indexing_buffer_time.inc(started.elapsed().as_nanos() as i64);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(pairs: &[(&str, &str)], heap: i64) -> Result<Config, EsException> {
        Config::parse(&|k| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string()), heap)
    }

    #[test]
    fn the_buffer_is_a_tenth_of_the_heap_within_its_bounds() {
        let gb = 1i64 << 30;
        let c = parse(&[], 4 * gb).unwrap();
        assert_eq!(c.indexing_buffer, (4 * gb) / 10);
        assert_eq!((c.inactive_time, c.interval), (Duration::from_secs(300), Duration::from_secs(5)));
        // the minimum of 48mb
        assert_eq!(parse(&[], 100 << 20).unwrap().indexing_buffer, 48 << 20);
        assert_eq!(parse(&[(MAX_INDEX_BUFFER_SIZE, "100mb")], 4 * gb).unwrap().indexing_buffer, 100 << 20);
        // an absolute size is taken as it is
        assert_eq!(parse(&[(INDEX_BUFFER_SIZE, "1mb")], 4 * gb).unwrap().indexing_buffer, 1 << 20);
        let e = parse(&[(MIN_INDEX_BUFFER_SIZE, "-1")], gb).unwrap_err();
        assert_eq!(e.reason, "failed to parse value [-1] for setting [indices.memory.min_index_buffer_size], must be >= [0]");
        let e = parse(&[(SHARD_MEMORY_INTERVAL, "-1")], gb).unwrap_err();
        assert_eq!(e.reason, "failed to parse value [-1] for setting [indices.memory.interval], must be >= [0ms]");
        assert!(parse(&[(PAUSE_INDEXING_ON_THROTTLE, "false")], gb).is_ok());
        assert_eq!(parse(&[(PAUSE_INDEXING_ON_THROTTLE, "true")], gb).unwrap_err().error_type, "feature_not_supported");
    }

    #[test]
    fn copies_order_by_shard_then_index() {
        let k = |shard, index: &str| ShardKey { shard, index: index.into(), uuid: "u".into() };
        let mut keys = [k(1, "a"), k(0, "b"), k(0, "a")];
        keys.sort_by(|a, b| a.compare(b));
        assert_eq!(keys, [k(0, "a"), k(0, "b"), k(1, "a")]);
    }

    #[test]
    fn operations_estimate_their_bytes() {
        assert_eq!(estimated_index_bytes("1", br#"{"a":1}"#), 2 + 7 + 12);
        assert_eq!(estimated_delete_bytes("1"), (es_codec::uid::encode_id("1").len() * 2 + 20) as i64);
    }
}
