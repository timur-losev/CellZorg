// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   threadpool/DefaultBuiltInExecutorBuilders.java (the pools and their
//     sizes), threadpool/ThreadPool.java (Names, the sizing helpers,
//     Info.toXContent, stats), threadpool/ThreadPoolStats.java,
//   index/engine/ThreadPoolMergeScheduler.java
//     (indices.merge.scheduler.use_thread_pool, default true),
//   the executors of the transport actions under action/, index/,
//     indices/, snapshots/, synonyms/ and tasks/, and of
//     modules/rest-root (rest_pool)
//
// The node's thread pools as Elasticsearch sizes them for the node's
// allocated processors (node.processors, which defaults to the available
// processors; no thread_pool.* setting is taken here), and the work this
// node does under each pool's name.
//
// This node answers each request on the thread that reads it, not on
// bounded pools: a pool's statistics count the requests whose work
// Elasticsearch runs on that pool. `active` is how many run now,
// `completed` how many finished, `largest` the most that ran at once, and
// `threads` the same (a pool keeps the threads it started); work beyond
// the pool's size shows as queued, and nothing is rejected (DIVERGENCES
// D-0069).

use std::sync::atomic::{AtomicI64, Ordering};

/// ThreadPool.ThreadPoolType
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PoolType {
    Fixed,
    Scaling,
}

impl PoolType {
    pub fn name(self) -> &'static str {
        match self {
            PoolType::Fixed => "fixed",
            PoolType::Scaling => "scaling",
        }
    }
}

/// ThreadPool.Info
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PoolInfo {
    pub name: &'static str,
    pub kind: PoolType,
    pub min: i32,
    pub max: i32,
    /// the keep alive of a scaling pool, in milliseconds
    pub keep_alive: Option<i64>,
    /// None for an unbounded queue
    pub queue_size: Option<i64>,
}

fn boundedby(value: i32, min: i32, max: i32) -> i32 {
    max.min(min.max(value))
}

/// ThreadPool.halfAllocatedProcessors
fn half(p: i32) -> i32 {
    (p + 1) / 2
}

fn half_max_five(p: i32) -> i32 {
    boundedby(half(p), 1, 5)
}

fn half_max_ten(p: i32) -> i32 {
    boundedby(half(p), 1, 10)
}

/// ThreadPool.searchOrGetThreadPoolSize
fn search_or_get(p: i32) -> i32 {
    p * 3 / 2 + 1
}

fn fixed(name: &'static str, size: i32, queue: i64) -> PoolInfo {
    PoolInfo { name, kind: PoolType::Fixed, min: size, max: size, keep_alive: None, queue_size: (queue >= 0).then_some(queue) }
}

fn scaling(name: &'static str, core: i32, max: i32, keep_alive: i64) -> PoolInfo {
    PoolInfo { name, kind: PoolType::Scaling, min: core, max, keep_alive: Some(keep_alive), queue_size: None }
}

/// DefaultBuiltInExecutorBuilders.getBuilders for `p` allocated
/// processors, in java.util.HashMap order of the pool names (the order
/// ThreadPool keeps its executors in, and nodes info lists them in).
/// The snapshot pool is sized for a heap of 750mb or more (this node's
/// notional heap, half the memory up to 31gb, always is).
pub fn pools(p: i32) -> Vec<PoolInfo> {
    let generic_max = boundedby(4 * p, 128, 512);
    let mut all = vec![
        scaling("generic", 4, generic_max, 30_000),
        fixed("write_coordination", p, 10000),
        fixed("write", p, (p * 750).max(10000) as i64),
        fixed("get", search_or_get(p), 1000),
        fixed("analyze", 1, 16),
        fixed("search", search_or_get(p), search_or_get(p) as i64 * 1000),
        fixed("search_coordination", half(p), 1000),
        fixed("auto_complete", (p / 4).max(1), 100),
        scaling("management", 1, boundedby(p, 1, 5), 300_000),
        scaling("flush", 1, half_max_five(p), 300_000),
        scaling("refresh", 1, half_max_ten(p), 300_000),
        scaling("warmer", 1, half_max_five(p), 300_000),
        scaling("snapshot", 1, 10, 300_000),
        scaling("snapshot_meta", 1, (p * 3).min(50), 30_000),
        scaling("fetch_shard_started", 1, 2 * p, 300_000),
        // indices.merge.scheduler.use_thread_pool (true): the merge pool,
        // indices.merge.thread_pool.max_size_factor 1.0
        scaling("merge", 1, p, 300_000),
        fixed("force_merge", (p / 8).max(1), -1),
        fixed("cluster_coordination", 1, -1),
        scaling("fetch_shard_store", 1, 2 * p, 300_000),
        fixed("system_read", half_max_five(p), 2000),
        fixed("system_write", half_max_five(p), 1000),
        fixed("system_write_coordination", half_max_five(p), 1000),
        fixed("system_critical_read", half_max_five(p), 2000),
        fixed("system_critical_write", half_max_five(p), 1500),
    ];
    let names: Vec<&str> = all.iter().map(|i| i.name).collect();
    let order = core_codec_lucene::java_hash::hash_map_order(&names);
    let mut ordered: Vec<PoolInfo> = Vec::with_capacity(all.len());
    for i in order {
        ordered.push(all[i].clone());
    }
    all.clear();
    ordered
}

/// node.processors, when the node was given it
static NODE_PROCESSORS: std::sync::OnceLock<f64> = std::sync::OnceLock::new();

/// Runtime.availableProcessors of this machine (EsExecutors'
/// MAX_NUM_PROCESSORS)
pub fn machine_processors() -> i32 {
    std::thread::available_parallelism().map(|n| n.get() as i32).unwrap_or(1)
}

/// EsExecutors.NODE_PROCESSORS_SETTING's parser: Double.parseDouble, a
/// finite count above 0 and at most the machine's processors, as
/// Processors keeps it (rounded HALF_UP to 5 decimals, at least 1E-5).
pub fn parse_node_processors(text: &str) -> Result<f64, String> {
    let failed = || format!("Failed to parse value [{text}] for setting [node.processors]");
    let count = es_data::java_fmt::java_parse_double(text).map_err(|_| failed())?;
    if !count.is_finite() {
        return Err(failed());
    }
    if count <= 0.0 {
        return Err(format!("{} must be > 0", failed()));
    }
    let max = machine_processors();
    if count > f64::from(max) {
        return Err(format!("{} must be <= {max}", failed()));
    }
    Ok(processors_count(count))
}

/// Processors(count): the count rounded HALF_UP to 5 decimal places from
/// its exact binary value (new BigDecimal(count)), at least 1E-5.
fn processors_count(count: f64) -> f64 {
    // the exact decimal expansion of a double in this range has fewer
    // than 80 fractional digits
    let exact = format!("{count:.80}");
    let (int_part, frac) = exact.split_once('.').expect("a fraction");
    let mut digits: Vec<u8> = format!("{int_part}{}", &frac[..5]).into_bytes();
    if frac.as_bytes()[5] >= b'5' {
        // carry the half up through the digits
        let mut i = digits.len();
        loop {
            if i == 0 {
                digits.insert(0, b'1');
                break;
            }
            i -= 1;
            if digits[i] == b'9' {
                digits[i] = b'0';
            } else {
                digits[i] += 1;
                break;
            }
        }
    }
    let text = String::from_utf8(digits).expect("digits");
    let (whole, places) = text.split_at(text.len() - 5);
    let rounded: f64 = format!("{whole}.{places}").parse().expect("a decimal");
    rounded.max(1e-5)
}

/// Installs node.processors at the node's start.
pub fn install_node_processors(processors: Option<f64>) {
    if let Some(p) = processors {
        let _ = NODE_PROCESSORS.set(p);
    }
}

/// EsExecutors.nodeProcessors: node.processors, else the machine's
pub fn node_processors() -> f64 {
    NODE_PROCESSORS.get().copied().unwrap_or_else(|| f64::from(machine_processors()))
}

/// EsExecutors.allocatedProcessors: node.processors rounded up
/// (Processors.roundUp).
pub fn allocated_processors() -> i32 {
    node_processors().ceil() as i32
}

/// Runtime.availableProcessors as the node's JVM sees it: Elasticsearch's
/// launcher hands node.processors to the JVM as its active processor
/// count (observed: node.processors 2 gives 2), taken here as the
/// allocated processors; else the machine's.
pub fn available_processors() -> i32 {
    if NODE_PROCESSORS.get().is_some() {
        allocated_processors()
    } else {
        machine_processors()
    }
}

/// ThreadPoolStats.Stats of one pool
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PoolStats {
    pub name: &'static str,
    pub threads: i64,
    pub queue: i64,
    pub active: i64,
    pub rejected: i64,
    pub largest: i64,
    pub completed: i64,
}

#[derive(Debug, Default)]
struct Counters {
    active: AtomicI64,
    largest: AtomicI64,
    completed: AtomicI64,
}

/// The work done under each pool's name.
#[derive(Debug)]
pub struct ThreadPools {
    infos: Vec<PoolInfo>,
    counters: Vec<Counters>,
}

/// Work counted on a pool until dropped.
pub struct PoolWork<'a> {
    counters: &'a Counters,
}

impl Drop for PoolWork<'_> {
    fn drop(&mut self) {
        self.counters.active.fetch_sub(1, Ordering::SeqCst);
        self.counters.completed.fetch_add(1, Ordering::SeqCst);
    }
}

impl ThreadPools {
    pub fn new(processors: i32) -> ThreadPools {
        let infos = pools(processors);
        let counters = infos.iter().map(|_| Counters::default()).collect();
        ThreadPools { infos, counters }
    }

    /// ThreadPool.info(): in the executors' order
    pub fn infos(&self) -> &[PoolInfo] {
        &self.infos
    }

    /// Counts a piece of work on the named pool while the result lives;
    /// None for a name that is not a pool here.
    pub fn run_on(&self, name: &str) -> Option<PoolWork<'_>> {
        let i = self.infos.iter().position(|p| p.name == name)?;
        let c = &self.counters[i];
        let now = c.active.fetch_add(1, Ordering::SeqCst) + 1;
        c.largest.fetch_max(now, Ordering::SeqCst);
        Some(PoolWork { counters: c })
    }

    /// ThreadPool.stats(): sorted by pool name (ThreadPoolStats sorts)
    pub fn stats(&self) -> Vec<PoolStats> {
        let mut stats: Vec<PoolStats> = self
            .infos
            .iter()
            .zip(&self.counters)
            .map(|(info, c)| {
                // the pool runs at most max pieces of work at once and
                // queues the rest
                let max = i64::from(info.max);
                let largest = c.largest.load(Ordering::SeqCst).min(max);
                let running = c.active.load(Ordering::SeqCst);
                PoolStats {
                    name: info.name,
                    threads: largest,
                    queue: (running - max).max(0),
                    active: running.min(max),
                    rejected: 0,
                    largest,
                    completed: c.completed.load(Ordering::SeqCst),
                }
            })
            .collect();
        stats.sort_by(|a, b| a.name.cmp(b.name));
        stats
    }
}

// The pool a REST API's request does its main work on in Elasticsearch: the
// executor of its node- or shard-level action where that is a named pool,
// else the executor of the action that coordinates it. Work done on the
// calling thread or on the master service belongs to no pool, and the
// request is not counted. Generated from the transport actions' executors
// in server/ and modules/ (e.g. TransportSearchAction forks each shard's
// query to search, TransportGetAction runs on get, TransportNodesAction's
// node work runs on management). Elasticsearch moves work on system
// indices to the system_* pools; this node keeps it on the ordinary pool
// (DIVERGENCES D-0069).
pub fn rest_pool(api: &str) -> Option<&'static str> {
    Some(match api {
        "indices.analyze" => "analyze",
        "indices.flush" => "flush",
        "clear_scroll" | "close_point_in_time" | "snapshot.status" | "tasks.cancel" => "generic",
        "exists" | "exists_source" | "explain" | "get" | "get_source" | "mget" |
        "mtermvectors" | "termvectors" => "get",
        "_internal.delete_desired_balance" | "_internal.get_desired_balance" | "cat.aliases" |
        "cat.allocation" | "capabilities" | "cat.circuit_breaker" | "cat.component_templates" | "cat.fielddata" | "cat.health" |
        "cat.indices" | "cat.master" | "cat.nodeattrs" | "cat.nodes" | "cat.plugins" |
        "cat.recovery" | "cat.segments" | "cat.shards" | "cat.snapshots" | "cat.tasks" |
        "cat.thread_pool" | "cluster.allocation_explain" | "cluster.info" | "cluster.health" | "cluster.state" |
        "cluster.stats" | "indices.add_block" | "indices.clear_cache" | "indices.close" |
        "indices.exists" | "indices.exists_alias" | "indices.forcemerge" | "indices.get" |
        "indices.get_alias" | "indices.get_field_mapping" | "indices.get_mapping" |
        "indices.get_settings" | "indices.put_mapping" | "indices.recovery" |
        "indices.reload_search_analyzers" | "indices.stats" | "nodes.info" | "nodes.stats" |
        "snapshot.get" | "tasks.list" => "management",
        "indices.refresh" => "refresh",
        "cat.count" | "count" | "msearch" | "msearch_template" | "render_search_template" | "scroll" | "search" |
        "search_template" => "search",
        "field_caps" | "open_point_in_time" => "search_coordination",
        "snapshot.cleanup_repository" | "snapshot.clone" | "snapshot.create" |
        "snapshot.create_repository" | "snapshot.delete" | "snapshot.verify_repository" => "snapshot",
        "snapshot.restore" => "snapshot_meta",
        "synonyms.get_synonym" | "synonyms.get_synonym_rule" | "synonyms.get_synonyms_sets" => "system_read",
        "synonyms.delete_synonym" | "synonyms.delete_synonym_rule" | "synonyms.put_synonym" |
        "synonyms.put_synonym_rule" => "system_write",
        "bulk" | "create" | "delete" | "index" | "update" => "write",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_processors_parse_as_processors_keeps_them() {
        assert_eq!(parse_node_processors("1").unwrap(), 1.0);
        assert_eq!(parse_node_processors(" 1.5d ").unwrap(), 1.5);
        // 1/64 = 0.015625: the tie rounds half up
        assert_eq!(processors_count(0.015625), 0.01563);
        assert_eq!(processors_count(0.000001), 1e-5);
        assert_eq!(processors_count(0.999996), 1.0);
        assert_eq!(parse_node_processors("x").unwrap_err(), "Failed to parse value [x] for setting [node.processors]");
        assert_eq!(parse_node_processors("NaN").unwrap_err(), "Failed to parse value [NaN] for setting [node.processors]");
        assert_eq!(parse_node_processors("0").unwrap_err(), "Failed to parse value [0] for setting [node.processors] must be > 0");
        let max = machine_processors();
        assert_eq!(
            parse_node_processors("100000").unwrap_err(),
            format!("Failed to parse value [100000] for setting [node.processors] must be <= {max}")
        );
    }

    #[test]
    fn pools_are_sized_for_the_processors() {
        let p = pools(20);
        let get = |n: &str| p.iter().find(|i| i.name == n).unwrap().clone();
        assert_eq!(p.len(), 24);
        assert_eq!(get("search"), fixed("search", 31, 31000));
        assert_eq!(get("write"), fixed("write", 20, 15000));
        assert_eq!(get("generic").max, 128);
        assert_eq!(get("management").max, 5);
        assert_eq!(get("force_merge").queue_size, None);
        assert_eq!(get("refresh").max, 10);
        assert_eq!(pools(2).iter().find(|i| i.name == "search").unwrap().max, 4);
    }

    #[test]
    fn work_is_counted_while_it_runs() {
        let pools = ThreadPools::new(4);
        {
            let _a = pools.run_on("search").unwrap();
            let _b = pools.run_on("search").unwrap();
            let s = pools.stats().into_iter().find(|s| s.name == "search").unwrap();
            assert_eq!((s.active, s.largest, s.completed), (2, 2, 0));
        }
        let s = pools.stats().into_iter().find(|s| s.name == "search").unwrap();
        assert_eq!((s.active, s.threads, s.completed), (0, 2, 2));
        assert!(pools.run_on("nope").is_none());
        {
            // analyze runs one piece of work at a time and queues the rest
            let _a = pools.run_on("analyze").unwrap();
            let _b = pools.run_on("analyze").unwrap();
            let s = pools.stats().into_iter().find(|s| s.name == "analyze").unwrap();
            assert_eq!((s.active, s.queue, s.largest), (1, 1, 1));
        }
        assert_eq!(rest_pool("search"), Some("search"));
        assert_eq!(rest_pool("indices.create"), None);
        let names: Vec<&str> = pools.stats().iter().map(|s| s.name).collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
    }
}
