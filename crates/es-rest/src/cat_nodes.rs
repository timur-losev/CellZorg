// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/cat/RestNodesAction.java (getTableWithHeader, buildTable,
//     calculatePercentage)
//   monitor/os/OsStats.java (Mem.getUsed, getUsedPercent),
//   monitor/fs/FsInfo.java (getTotal)
//
// GET /_cat/nodes: one row per node of the cluster state (this node, then
// the nodes that joined it), from its node info (process, HTTP, build,
// JVM) and its node statistics (OS, process, file system, JVM, indices,
// scripts); a joined node's are asked over the wire.
//
// This node has no JVM: its heap and JDK columns and its uptime come from
// the figures it reports in place of a JVM's (nodes_info local_jvm_info,
// nodes_stats local_jvm_stats; DIVERGENCES D-0034). No scripts run here,
// so its script counters are zeros.

use es_index::errors::EsException;
use es_index::stats::{CommonStats, CommonStatsFlags};

use es_transport::discovery::DiscoveryNode;
use es_transport::node_info::NodeInfo;
use es_transport::node_stats_answer::NodeStatsAnswer;

use crate::action::Node;
use crate::cat::{build_response, cat_request, Table, Value};
use crate::cat_indices::{bytes, long, stat_cell};
use crate::http::Response;
use crate::os_probe::{calculate_percentage, os_stats, process_stats, used};
use crate::rest::RestRequest;

/// getTableWithHeader: name and attributes of each column
const HEADERS: &[(&str, &str)] = &[
    ("id", "default:false;alias:id,nodeId;desc:unique node id"),
    ("pid", "default:false;alias:p;desc:process id"),
    ("ip", "alias:i;desc:ip address"),
    ("port", "default:false;alias:po;desc:bound transport port"),
    ("http_address", "default:false;alias:http;desc:bound http address"),
    ("version", "default:false;alias:v;desc:es version"),
    ("type", "default:false;alias:t;desc:es distribution type"),
    ("build", "default:false;alias:b;desc:es build hash"),
    ("jdk", "default:false;alias:j;desc:jdk version"),
    ("disk.total", "default:false;alias:dt,diskTotal;text-align:right;desc:total disk space"),
    ("disk.used", "default:false;alias:du,diskUsed;text-align:right;desc:used disk space"),
    ("disk.avail", "default:false;alias:d,da,disk,diskAvail;text-align:right;desc:available disk space"),
    ("disk.used_percent", "default:false;alias:dup,diskUsedPercent;text-align:right;desc:used disk space percentage"),
    ("heap.current", "default:false;alias:hc,heapCurrent;text-align:right;desc:used heap"),
    ("heap.percent", "alias:hp,heapPercent;text-align:right;desc:used heap ratio"),
    ("heap.max", "default:false;alias:hm,heapMax;text-align:right;desc:max configured heap"),
    ("ram.current", "default:false;alias:rc,ramCurrent;text-align:right;desc:used machine memory"),
    ("ram.percent", "alias:rp,ramPercent;text-align:right;desc:used machine memory ratio"),
    ("ram.max", "default:false;alias:rm,ramMax;text-align:right;desc:total machine memory"),
    ("file_desc.current", "default:false;alias:fdc,fileDescriptorCurrent;text-align:right;desc:used file descriptors"),
    ("file_desc.percent", "default:false;alias:fdp,fileDescriptorPercent;text-align:right;desc:used file descriptor ratio"),
    ("file_desc.max", "default:false;alias:fdm,fileDescriptorMax;text-align:right;desc:max file descriptors"),
    ("cpu", "alias:cpu;text-align:right;desc:recent cpu usage"),
    ("load_1m", "alias:l;text-align:right;desc:1m load avg"),
    ("load_5m", "alias:l;text-align:right;desc:5m load avg"),
    ("load_15m", "alias:l;text-align:right;desc:15m load avg"),
    ("available_processors", "default:false;alias:ap;text-align:right;desc:available processors"),
    ("uptime", "default:false;alias:u;text-align:right;desc:node uptime"),
    ("node.role", "alias:r,role,nodeRole;desc:m:master eligible node, d:data node, i:ingest node, -:coordinating node only"),
    ("master", "alias:m;desc:*:current master"),
    ("name", "alias:n;desc:node name"),
    ("completion.size", "alias:cs,completionSize;default:false;text-align:right;desc:size of completion"),
    ("fielddata.memory_size", "alias:fm,fielddataMemory;default:false;text-align:right;desc:used fielddata cache"),
    ("fielddata.evictions", "alias:fe,fielddataEvictions;default:false;text-align:right;desc:fielddata evictions"),
    ("query_cache.memory_size", "alias:qcm,queryCacheMemory;default:false;text-align:right;desc:used query cache"),
    ("query_cache.evictions", "alias:qce,queryCacheEvictions;default:false;text-align:right;desc:query cache evictions"),
    ("query_cache.hit_count", "alias:qchc,queryCacheHitCount;default:false;text-align:right;desc:query cache hit counts"),
    ("query_cache.miss_count", "alias:qcmc,queryCacheMissCount;default:false;text-align:right;desc:query cache miss counts"),
    ("request_cache.memory_size", "alias:rcm,requestCacheMemory;default:false;text-align:right;desc:used request cache"),
    ("request_cache.evictions", "alias:rce,requestCacheEvictions;default:false;text-align:right;desc:request cache evictions"),
    ("request_cache.hit_count", "alias:rchc,requestCacheHitCount;default:false;text-align:right;desc:request cache hit counts"),
    ("request_cache.miss_count", "alias:rcmc,requestCacheMissCount;default:false;text-align:right;desc:request cache miss counts"),
    ("flush.total", "alias:ft,flushTotal;default:false;text-align:right;desc:number of flushes"),
    ("flush.total_time", "alias:ftt,flushTotalTime;default:false;text-align:right;desc:time spent in flush"),
    ("get.current", "alias:gc,getCurrent;default:false;text-align:right;desc:number of current get ops"),
    ("get.time", "alias:gti,getTime;default:false;text-align:right;desc:time spent in get"),
    ("get.total", "alias:gto,getTotal;default:false;text-align:right;desc:number of get ops"),
    ("get.exists_time", "alias:geti,getExistsTime;default:false;text-align:right;desc:time spent in successful gets"),
    ("get.exists_total", "alias:geto,getExistsTotal;default:false;text-align:right;desc:number of successful gets"),
    ("get.missing_time", "alias:gmti,getMissingTime;default:false;text-align:right;desc:time spent in failed gets"),
    ("get.missing_total", "alias:gmto,getMissingTotal;default:false;text-align:right;desc:number of failed gets"),
    ("indexing.delete_current", "alias:idc,indexingDeleteCurrent;default:false;text-align:right;desc:number of current deletions"),
    ("indexing.delete_time", "alias:idti,indexingDeleteTime;default:false;text-align:right;desc:time spent in deletions"),
    ("indexing.delete_total", "alias:idto,indexingDeleteTotal;default:false;text-align:right;desc:number of delete ops"),
    ("indexing.index_current", "alias:iic,indexingIndexCurrent;default:false;text-align:right;desc:number of current indexing ops"),
    ("indexing.index_time", "alias:iiti,indexingIndexTime;default:false;text-align:right;desc:time spent in indexing"),
    ("indexing.index_total", "alias:iito,indexingIndexTotal;default:false;text-align:right;desc:number of indexing ops"),
    ("indexing.index_failed", "alias:iif,indexingIndexFailed;default:false;text-align:right;desc:number of failed indexing ops"),
    ("indexing.index_failed_due_to_version_conflict", "alias:iifvc,indexingIndexFailedDueToVersionConflict;default:false;text-align:right;desc:number of failed indexing ops due to version conflict"),
    ("merges.current", "alias:mc,mergesCurrent;default:false;text-align:right;desc:number of current merges"),
    ("merges.current_docs", "alias:mcd,mergesCurrentDocs;default:false;text-align:right;desc:number of current merging docs"),
    ("merges.current_size", "alias:mcs,mergesCurrentSize;default:false;text-align:right;desc:size of current merges"),
    ("merges.total", "alias:mt,mergesTotal;default:false;text-align:right;desc:number of completed merge ops"),
    ("merges.total_docs", "alias:mtd,mergesTotalDocs;default:false;text-align:right;desc:docs merged"),
    ("merges.total_size", "alias:mts,mergesTotalSize;default:false;text-align:right;desc:size merged"),
    ("merges.total_time", "alias:mtt,mergesTotalTime;default:false;text-align:right;desc:time spent in merges"),
    ("refresh.total", "alias:rto,refreshTotal;default:false;text-align:right;desc:total refreshes"),
    ("refresh.time", "alias:rti,refreshTime;default:false;text-align:right;desc:time spent in refreshes"),
    ("refresh.external_total", "alias:rto,refreshTotal;default:false;text-align:right;desc:total external refreshes"),
    ("refresh.external_time", "alias:rti,refreshTime;default:false;text-align:right;desc:time spent in external refreshes"),
    ("refresh.listeners", "alias:rli,refreshListeners;default:false;text-align:right;desc:number of pending refresh listeners"),
    ("script.compilations", "alias:scrcc,scriptCompilations;default:false;text-align:right;desc:script compilations"),
    ("script.cache_evictions", "alias:scrce,scriptCacheEvictions;default:false;text-align:right;desc:script cache evictions"),
    ("script.compilation_limit_triggered", "alias:scrclt,scriptCacheCompilationLimitTriggered;default:false;text-align:right;desc:script cache compilation limit triggered"),
    ("search.fetch_current", "alias:sfc,searchFetchCurrent;default:false;text-align:right;desc:current fetch phase ops"),
    ("search.fetch_time", "alias:sfti,searchFetchTime;default:false;text-align:right;desc:time spent in fetch phase"),
    ("search.fetch_total", "alias:sfto,searchFetchTotal;default:false;text-align:right;desc:total fetch ops"),
    ("search.open_contexts", "alias:so,searchOpenContexts;default:false;text-align:right;desc:open search contexts"),
    ("search.query_current", "alias:sqc,searchQueryCurrent;default:false;text-align:right;desc:current query phase ops"),
    ("search.query_time", "alias:sqti,searchQueryTime;default:false;text-align:right;desc:time spent in query phase"),
    ("search.query_total", "alias:sqto,searchQueryTotal;default:false;text-align:right;desc:total query phase ops"),
    ("search.scroll_current", "alias:scc,searchScrollCurrent;default:false;text-align:right;desc:open scroll contexts"),
    ("search.scroll_time", "alias:scti,searchScrollTime;default:false;text-align:right;desc:time scroll contexts held open"),
    ("search.scroll_total", "alias:scto,searchScrollTotal;default:false;text-align:right;desc:completed scroll contexts"),
    ("segments.count", "alias:sc,segmentsCount;default:false;text-align:right;desc:number of segments"),
    ("segments.memory", "alias:sm,segmentsMemory;default:false;text-align:right;desc:memory used by segments"),
    ("segments.index_writer_memory", "alias:siwm,segmentsIndexWriterMemory;default:false;text-align:right;desc:memory used by index writer"),
    ("segments.version_map_memory", "alias:svmm,segmentsVersionMapMemory;default:false;text-align:right;desc:memory used by version map"),
    ("segments.fixed_bitset_memory", "alias:sfbm,fixedBitsetMemory;default:false;text-align:right;desc:memory used by fixed bit sets for nested object field types and type filters for types referred in _parent fields"),
    ("suggest.current", "alias:suc,suggestCurrent;default:false;text-align:right;desc:number of current suggest ops"),
    ("suggest.time", "alias:suti,suggestTime;default:false;text-align:right;desc:time spend in suggest"),
    ("suggest.total", "alias:suto,suggestTotal;default:false;text-align:right;desc:number of suggest ops"),
    ("bulk.total_operations", "alias:bto,bulkTotalOperations;default:false;text-align:right;desc:number of bulk shard ops"),
    ("bulk.total_time", "alias:btti,bulkTotalTime;default:false;text-align:right;desc:time spend in shard bulk"),
    ("bulk.total_size_in_bytes", "alias:btsi,bulkTotalSizeInBytes;default:false;text-align:right;desc:total size in bytes of shard bulk"),
    ("bulk.avg_time", "alias:bati,bulkAvgTime;default:false;text-align:right;desc:average time spend in shard bulk"),
    ("bulk.avg_size_in_bytes", "alias:basi,bulkAvgSizeInBytes;default:false;text-align:right;desc:average size in bytes of shard bulk"),
    ("shard_stats.total_count", "alias:sstc,shards,shardStatsTotalCount;default:false;text-align:right;desc:number of shards assigned"),
    ("mappings.total_count", "alias:mtc,mappingsTotalCount;default:false;text-align:right;desc:number of mappings"),
    ("mappings.total_estimated_overhead_in_bytes", "alias:mteo,mappingsTotalEstimatedOverheadInBytes;default:false;text-align:right;desc:estimated overhead in bytes of mappings"),
];

fn table_with_header(_: &RestRequest) -> Table {
    let mut table = Table::new();
    table.start_headers();
    for (name, attrs) in HEADERS {
        table.add_cell_attr(*name, attrs);
    }
    table.end_headers();
    table
}

/// RestNodesAction.calculatePercentage: (short) (100 * used / max),
/// truncated; 0 when max <= 0.
fn file_descriptor_percent(used: i64, max: i64) -> i32 {
    if max <= 0 {
        0
    } else {
        i32::from(((100.0 * used as f64) / max as f64) as i64 as i16)
    }
}

/// A load average figure: FormattedDouble.format2DecimalPlaces, null when
/// unknown (-1).
fn load(v: Option<f64>) -> Value {
    match v {
        Some(v) if v != -1.0 => Value::two_decimals(v),
        _ => Value::Null,
    }
}

/// The index of the first statistics column (completion.size).
const FIRST_STAT: usize = 31;

/// The columns from completion.size on: the node's indices statistics,
/// its script statistics, its shard count and its mappings.
fn stat_column(column: &str, s: &CommonStats) -> Value {
    match column {
        "query_cache.hit_count" => long(s.query_cache.as_ref().map(|q| q.hit_count)),
        "query_cache.miss_count" => long(s.query_cache.as_ref().map(|q| q.miss_count)),
        // ScriptStats: no script is compiled here
        "script.compilations" | "script.cache_evictions" | "script.compilation_limit_triggered" => Value::Long(0),
        // ByteSizeValue.ZERO (segments no longer account heap memory)
        "segments.memory" => bytes(s.segments.as_ref().map(|_| 0)),
        "shard_stats.total_count" => long(s.shards.as_ref().map(|c| c.total_count)),
        "mappings.total_count" => long(s.node_mappings.as_ref().map(|m| m.total_count)),
        "mappings.total_estimated_overhead_in_bytes" => bytes(s.node_mappings.as_ref().map(|m| m.total_estimated_overhead)),
        _ => stat_cell(column, s),
    }
}

/// GET /_cat/nodes
pub fn cat_nodes(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    cat_request(req, table_with_header, |req| {
        let full_id = req.param_as_bool("full_id", false)?;
        let _master_timeout = req.param_as_time("master_timeout")?;
        let include_unloaded_segments = req.param_as_bool("include_unloaded_segments", false)?;
        req.finish_prepare()?;

        let joined = joined_nodes(node, include_unloaded_segments);
        let indices = node.indices_service()?;
        let stats = indices.node_indices_stats(&CommonStatsFlags::all())?.stats;
        let os = os_stats();
        let process = process_stats();
        let fs = crate::fs_probe::fs_info(indices.data_path());
        let local = &node.local;

        let mut table = table_with_header(req);
        table.start_row();
        let id: String = if full_id { local.id.clone() } else { local.id.chars().take(4).collect() };
        table.add_cell(id);
        table.add_cell(Value::Long(i64::from(std::process::id())));
        table.add_cell(local.host_address.as_str());
        let port = local.transport_address.rsplit_once(':').and_then(|(_, p)| p.parse::<i32>().ok());
        table.add_cell(Value::opt_int(port));
        table.add_cell(local.http_address.as_str());

        table.add_cell(crate::root::VERSION_NUMBER);
        table.add_cell(crate::root::BUILD_TYPE);
        table.add_cell(crate::root::BUILD_HASH);
        let jvm_info = crate::nodes_info::local_jvm_info();
        let jvm = crate::nodes_stats::local_jvm_stats();
        table.add_cell(Value::Str(jvm_info.version.clone()));

        match fs {
            Some(fs) => {
                let used_disk = fs.total - fs.available;
                let ratio = if fs.total == 0 { 1.0 } else { used_disk as f64 / fs.total as f64 };
                table.add_cell(Value::Bytes(fs.total));
                table.add_cell(Value::Bytes(used_disk));
                table.add_cell(Value::Bytes(fs.available));
                table.add_cell(Value::two_decimals(100.0 * ratio));
            }
            None => {
                for _ in 0..4 {
                    table.add_cell(Value::Null);
                }
            }
        }

        table.add_cell(Value::Bytes(jvm.heap_used));
        table.add_cell(Value::Int(i32::from(jvm.heap_used_percent())));
        table.add_cell(Value::Bytes(jvm_info.mem.heap_max));
        let mem_used = used(os.mem_total, os.mem_free);
        table.add_cell(Value::Bytes(mem_used));
        table.add_cell(Value::Int(i32::from(calculate_percentage(mem_used, os.mem_total))));
        table.add_cell(Value::Bytes(os.mem_total));
        table.add_cell(Value::Long(process.open_file_descriptors));
        table.add_cell(Value::Int(file_descriptor_percent(process.open_file_descriptors, process.max_file_descriptors)));
        table.add_cell(Value::Long(process.max_file_descriptors));

        table.add_cell(os.cpu_percent.to_string());
        let load_average = os.load_average;
        for i in 0..3 {
            table.add_cell(load(load_average.map(|l| l[i])));
        }
        table.add_cell(Value::Int(os.available_processors));
        table.add_cell(Value::millis(jvm.uptime_millis));

        table.add_cell(crate::cat_allocation::role_abbreviations(&local.roles));
        // the only node is the elected master
        table.add_cell("*");
        table.add_cell(local.name.as_str());

        for (column, _) in &HEADERS[FIRST_STAT..] {
            table.add_cell(stat_column(column, &stats));
        }
        table.end_row();
        for (n, info, stats) in &joined {
            joined_row(&mut table, full_id, n, info.as_ref(), stats.as_ref());
        }
        build_response(&table, req)
    })
}

type Joined = (DiscoveryNode, Option<NodeInfo>, Option<NodeStatsAnswer>);

/// The nodes that joined this one, each with its node info (jvm, os,
/// process, http) and its node statistics (every index statistic at the
/// node level, jvm, os, fs, process, script) as the nodes info and nodes
/// stats actions ask for them: a node that fails either has no such
/// columns (its cells empty)
fn joined_nodes(node: &Node, include_unloaded_segments: bool) -> Vec<Joined> {
    let targets = crate::node_fanout::followers(node);
    if targets.is_empty() {
        return Vec::new();
    }
    let timeout = crate::node_fanout::timeout_of(None);
    let mut out = es_codec::stream::StreamOut::new();
    let info_metrics: Vec<String> = ["jvm", "os", "process", "http"].iter().map(|m| m.to_string()).collect();
    es_transport::node_info::write_request(&mut out, &info_metrics);
    let infos = crate::node_fanout::send_to_nodes(&targets, es_transport::node_info::NODE_ACTION_NAME, &out.into_bytes(), timeout);
    let mut flags = CommonStatsFlags::all();
    flags.include_unloaded_segments = include_unloaded_segments;
    let request = es_transport::node_stats::NodeStatsRequest {
        flags,
        metrics: vec!["os", "process", "jvm", "fs", "script"],
        include_shards_stats: false,
    };
    let mut out = es_codec::stream::StreamOut::new();
    request.write(&mut out);
    let stats = crate::node_fanout::send_to_nodes(&targets, es_transport::node_stats::NODE_ACTION_NAME, &out.into_bytes(), timeout);
    targets
        .into_iter()
        .zip(infos.into_iter().zip(stats))
        .map(|((n, connection), (info, stats))| {
            let info = info.ok().and_then(|bytes| NodeInfo::read(&bytes).ok());
            let stats = stats.ok().and_then(|bytes| NodeStatsAnswer::read(&bytes, connection.version()).ok());
            (n, info, stats)
        })
        .collect()
}

/// buildTable's row of a node that joined this one (this node is the
/// elected master)
fn joined_row(table: &mut Table, full_id: bool, n: &DiscoveryNode, info: Option<&NodeInfo>, stats: Option<&NodeStatsAnswer>) {
    let jvm_info = info.and_then(|i| i.jvm.as_ref());
    let jvm = stats.and_then(|s| s.jvm.as_ref());
    let os = stats.and_then(|s| s.os.as_ref());
    let process = stats.and_then(|s| s.process.as_ref());
    let indices = stats.and_then(|s| s.indices.as_ref());
    table.start_row();
    table.add_cell(if full_id { n.id.clone() } else { n.id.chars().take(4).collect() });
    table.add_cell(info.and_then(|i| i.process.as_ref()).map_or(Value::Null, |p| Value::Long(p.id)));
    table.add_cell(n.host_address.as_str());
    table.add_cell(Value::Int(n.address.port));
    // NetworkAddress.format of the HTTP publish address
    table.add_cell(info.and_then(|i| i.http.as_ref()).map_or_else(|| "-".to_string(), |(h, _)| h.publish.describe()));
    // getBuildVersion: the version read with the node
    table.add_cell(es_transport::discovery::version_string(n.version));
    // Build.Type.displayName, an unknown type UNKNOWN
    table.add_cell(info.map_or(Value::Null, |i| {
        let t = i.build.build_type.as_str();
        Value::Str(if ["deb", "docker", "rpm", "tar", "zip"].contains(&t) { t } else { "unknown" }.to_string())
    }));
    table.add_cell(info.map_or(Value::Null, |i| Value::Str(i.build.hash.clone())));
    table.add_cell(jvm_info.map_or(Value::Null, |j| Value::Str(j.version.clone())));

    match stats.and_then(|s| s.fs.as_ref()) {
        Some(fs) => {
            let total = crate::nodes_stats::fs_total(fs);
            let used_disk = total.total - total.available;
            let ratio = if total.total == 0 { 1.0 } else { used_disk as f64 / total.total as f64 };
            table.add_cell(Value::Bytes(total.total));
            table.add_cell(Value::Bytes(used_disk));
            table.add_cell(Value::Bytes(total.available));
            table.add_cell(Value::two_decimals(100.0 * ratio));
        }
        None => {
            for _ in 0..4 {
                table.add_cell(Value::Null);
            }
        }
    }

    table.add_cell(jvm.map_or(Value::Null, |j| Value::Bytes(j.heap_used)));
    table.add_cell(jvm.map_or(Value::Null, |j| Value::Int(i32::from(j.heap_used_percent()))));
    table.add_cell(jvm_info.map_or(Value::Null, |j| Value::Bytes(j.mem.heap_max)));
    let mem_used = os.map(|o| used(o.mem_total, o.mem_free));
    table.add_cell(mem_used.map_or(Value::Null, Value::Bytes));
    table.add_cell(os.map_or(Value::Null, |o| Value::Int(i32::from(calculate_percentage(used(o.mem_total, o.mem_free), o.mem_total)))));
    table.add_cell(os.map_or(Value::Null, |o| Value::Bytes(o.mem_total)));
    table.add_cell(process.map_or(Value::Null, |p| Value::Long(p.open_file_descriptors)));
    table.add_cell(
        process.map_or(Value::Null, |p| Value::Int(file_descriptor_percent(p.open_file_descriptors, p.max_file_descriptors))),
    );
    table.add_cell(process.map_or(Value::Null, |p| Value::Long(p.max_file_descriptors)));

    table.add_cell(os.map_or(Value::Null, |o| Value::Str(o.cpu_percent.to_string())));
    let load_average = os.and_then(|o| o.load_average.as_ref());
    for i in 0..3 {
        table.add_cell(load(load_average.and_then(|l| l.get(i).copied())));
    }
    table.add_cell(os.map_or(Value::Null, |o| Value::Int(o.available_processors)));
    table.add_cell(jvm.map_or(Value::Null, |j| Value::millis(j.uptime_millis)));

    let roles: Vec<&str> = n.roles.iter().map(String::as_str).collect();
    table.add_cell(crate::cat_allocation::role_abbreviations(&roles));
    table.add_cell("-");
    table.add_cell(n.name.as_str());

    let script = stats.and_then(|s| s.script.as_ref());
    for (column, _) in &HEADERS[FIRST_STAT..] {
        let cell = match *column {
            // ScriptStats: the totals are the histories' totals
            "script.compilations" => script.map_or(Value::Null, |s| Value::Long(s.compilations_history[3])),
            "script.cache_evictions" => script.map_or(Value::Null, |s| Value::Long(s.cache_evictions_history[3])),
            "script.compilation_limit_triggered" => script.map_or(Value::Null, |s| Value::Long(s.compilation_limit_triggered)),
            _ => indices.map_or(Value::Null, |i| stat_column(column, &i.stats)),
        };
        table.add_cell(cell);
    }
    table.end_row();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_statistics_start_at_completion() {
        assert_eq!(HEADERS[FIRST_STAT].0, "completion.size");
        assert_eq!(HEADERS.len(), 100);
        for (column, _) in &HEADERS[FIRST_STAT..] {
            stat_column(column, &CommonStats::default());
        }
    }

    #[test]
    fn file_descriptor_percent_truncates() {
        assert_eq!(file_descriptor_percent(2, 3), 66);
        assert_eq!(file_descriptor_percent(-1, -1), 0);
    }
}
