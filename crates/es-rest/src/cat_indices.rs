// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/rest/action/cat/RestIndicesAction.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Also: action/admin/indices/stats/CommonStats.java (getTotalMemory) and the
// getters of the stats it holds (GetStats.getCount/getTime, QueryCacheStats.getEvictions);
// action/admin/cluster/state/TransportClusterStateAction.java (buildResponse: the
// metadata of the indices named).
//
// GET /_cat/indices[/{index}]: one row per index the get-settings request
// resolves (in its HashMap's order), with the index's health, state and
// metadata, and its primaries' and all copies' statistics.

use es_index::blocks::BlockLevel;
use es_index::errors::EsException;
use es_index::stats::{CommonStats, CommonStatsFlags};

use crate::action::Node;
use crate::cat::{build_response, cat_request, Table, Value};
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::resolver::{concrete_index_names, Project};
use crate::http::Response;
use crate::rest::RestRequest;
use core_codec_lucene::java_hash::JavaHashSet;
use es_codec::index_metadata::SettingValue;

/// IndicesOptions.STRICT_EXPAND_OPEN_CLOSED (strictExpand())
const STRICT_EXPAND: IndicesOptions = IndicesOptions {
    ignore_unavailable: false,
    match_open: true,
    match_closed: true,
    include_hidden: false,
    allow_no_indices: true,
    allow_alias_to_multiple_indices: true,
    allow_closed_indices: true,
    allow_selectors: true,
    include_failure_indices: false,
    ignore_throttled: false,
    ignore_aliases: false,
};

/// getTableWithHeader: name and attributes of each column
const HEADERS: &[(&str, &str)] = &[
    ("health", "alias:h;desc:current health status"),
    ("status", "alias:s;desc:open/close status"),
    ("index", "alias:i,idx;desc:index name"),
    ("uuid", "alias:id,uuid;desc:index uuid"),
    ("pri", "alias:p,shards.primary,shardsPrimary;text-align:right;desc:number of primary shards"),
    ("rep", "alias:r,shards.replica,shardsReplica;text-align:right;desc:number of replica shards"),
    ("docs.count", "alias:dc,docsCount;text-align:right;desc:available docs"),
    ("docs.deleted", "alias:dd,docsDeleted;text-align:right;desc:deleted docs"),
    ("creation.date", "alias:cd;default:false;desc:index creation date (millisecond value)"),
    ("creation.date.string", "alias:cds;default:false;desc:index creation date (as string)"),
    ("store.size", "sibling:pri;alias:ss,storeSize;text-align:right;desc:store size of primaries & replicas"),
    ("pri.store.size", "text-align:right;desc:store size of primaries"),
    ("dataset.size", "text-align:right;desc:total size of dataset"),
    ("completion.size", "sibling:pri;alias:cs,completionSize;default:false;text-align:right;desc:size of completion"),
    ("pri.completion.size", "default:false;text-align:right;desc:size of completion"),
    ("fielddata.memory_size", "sibling:pri;alias:fm,fielddataMemory;default:false;text-align:right;desc:used fielddata cache"),
    ("pri.fielddata.memory_size", "default:false;text-align:right;desc:used fielddata cache"),
    ("fielddata.evictions", "sibling:pri;alias:fe,fielddataEvictions;default:false;text-align:right;desc:fielddata evictions"),
    ("pri.fielddata.evictions", "default:false;text-align:right;desc:fielddata evictions"),
    ("query_cache.memory_size", "sibling:pri;alias:qcm,queryCacheMemory;default:false;text-align:right;desc:used query cache"),
    ("pri.query_cache.memory_size", "default:false;text-align:right;desc:used query cache"),
    ("query_cache.evictions", "sibling:pri;alias:qce,queryCacheEvictions;default:false;text-align:right;desc:query cache evictions"),
    ("pri.query_cache.evictions", "default:false;text-align:right;desc:query cache evictions"),
    ("request_cache.memory_size", "sibling:pri;alias:rcm,requestCacheMemory;default:false;text-align:right;desc:used request cache"),
    ("pri.request_cache.memory_size", "default:false;text-align:right;desc:used request cache"),
    ("request_cache.evictions", "sibling:pri;alias:rce,requestCacheEvictions;default:false;text-align:right;desc:request cache evictions"),
    ("pri.request_cache.evictions", "default:false;text-align:right;desc:request cache evictions"),
    ("request_cache.hit_count", "sibling:pri;alias:rchc,requestCacheHitCount;default:false;text-align:right;desc:request cache hit count"),
    ("pri.request_cache.hit_count", "default:false;text-align:right;desc:request cache hit count"),
    ("request_cache.miss_count", "sibling:pri;alias:rcmc,requestCacheMissCount;default:false;text-align:right;desc:request cache miss count"),
    ("pri.request_cache.miss_count", "default:false;text-align:right;desc:request cache miss count"),
    ("flush.total", "sibling:pri;alias:ft,flushTotal;default:false;text-align:right;desc:number of flushes"),
    ("pri.flush.total", "default:false;text-align:right;desc:number of flushes"),
    ("flush.total_time", "sibling:pri;alias:ftt,flushTotalTime;default:false;text-align:right;desc:time spent in flush"),
    ("pri.flush.total_time", "default:false;text-align:right;desc:time spent in flush"),
    ("get.current", "sibling:pri;alias:gc,getCurrent;default:false;text-align:right;desc:number of current get ops"),
    ("pri.get.current", "default:false;text-align:right;desc:number of current get ops"),
    ("get.time", "sibling:pri;alias:gti,getTime;default:false;text-align:right;desc:time spent in get"),
    ("pri.get.time", "default:false;text-align:right;desc:time spent in get"),
    ("get.total", "sibling:pri;alias:gto,getTotal;default:false;text-align:right;desc:number of get ops"),
    ("pri.get.total", "default:false;text-align:right;desc:number of get ops"),
    ("get.exists_time", "sibling:pri;alias:geti,getExistsTime;default:false;text-align:right;desc:time spent in successful gets"),
    ("pri.get.exists_time", "default:false;text-align:right;desc:time spent in successful gets"),
    ("get.exists_total", "sibling:pri;alias:geto,getExistsTotal;default:false;text-align:right;desc:number of successful gets"),
    ("pri.get.exists_total", "default:false;text-align:right;desc:number of successful gets"),
    ("get.missing_time", "sibling:pri;alias:gmti,getMissingTime;default:false;text-align:right;desc:time spent in failed gets"),
    ("pri.get.missing_time", "default:false;text-align:right;desc:time spent in failed gets"),
    ("get.missing_total", "sibling:pri;alias:gmto,getMissingTotal;default:false;text-align:right;desc:number of failed gets"),
    ("pri.get.missing_total", "default:false;text-align:right;desc:number of failed gets"),
    ("indexing.delete_current", "sibling:pri;alias:idc,indexingDeleteCurrent;default:false;text-align:right;desc:number of current deletions"),
    ("pri.indexing.delete_current", "default:false;text-align:right;desc:number of current deletions"),
    ("indexing.delete_time", "sibling:pri;alias:idti,indexingDeleteTime;default:false;text-align:right;desc:time spent in deletions"),
    ("pri.indexing.delete_time", "default:false;text-align:right;desc:time spent in deletions"),
    ("indexing.delete_total", "sibling:pri;alias:idto,indexingDeleteTotal;default:false;text-align:right;desc:number of delete ops"),
    ("pri.indexing.delete_total", "default:false;text-align:right;desc:number of delete ops"),
    ("indexing.index_current", "sibling:pri;alias:iic,indexingIndexCurrent;default:false;text-align:right;desc:number of current indexing ops"),
    ("pri.indexing.index_current", "default:false;text-align:right;desc:number of current indexing ops"),
    ("indexing.index_time", "sibling:pri;alias:iiti,indexingIndexTime;default:false;text-align:right;desc:time spent in indexing"),
    ("pri.indexing.index_time", "default:false;text-align:right;desc:time spent in indexing"),
    ("indexing.index_total", "sibling:pri;alias:iito,indexingIndexTotal;default:false;text-align:right;desc:number of indexing ops"),
    ("pri.indexing.index_total", "default:false;text-align:right;desc:number of indexing ops"),
    ("indexing.index_failed", "sibling:pri;alias:iif,indexingIndexFailed;default:false;text-align:right;desc:number of failed indexing ops"),
    ("pri.indexing.index_failed", "default:false;text-align:right;desc:number of failed indexing ops"),
    ("indexing.index_failed_due_to_version_conflict", "sibling:pri;alias:iifvc,indexingIndexFailedDueToVersionConflict;default:false;text-align:right;desc:number of failed indexing ops due to version conflict"),
    ("pri.indexing.index_failed_due_to_version_conflict", "default:false;text-align:right;desc:number of failed indexing ops due to version conflict"),
    ("merges.current", "sibling:pri;alias:mc,mergesCurrent;default:false;text-align:right;desc:number of current merges"),
    ("pri.merges.current", "default:false;text-align:right;desc:number of current merges"),
    ("merges.current_docs", "sibling:pri;alias:mcd,mergesCurrentDocs;default:false;text-align:right;desc:number of current merging docs"),
    ("pri.merges.current_docs", "default:false;text-align:right;desc:number of current merging docs"),
    ("merges.current_size", "sibling:pri;alias:mcs,mergesCurrentSize;default:false;text-align:right;desc:size of current merges"),
    ("pri.merges.current_size", "default:false;text-align:right;desc:size of current merges"),
    ("merges.total", "sibling:pri;alias:mt,mergesTotal;default:false;text-align:right;desc:number of completed merge ops"),
    ("pri.merges.total", "default:false;text-align:right;desc:number of completed merge ops"),
    ("merges.total_docs", "sibling:pri;alias:mtd,mergesTotalDocs;default:false;text-align:right;desc:docs merged"),
    ("pri.merges.total_docs", "default:false;text-align:right;desc:docs merged"),
    ("merges.total_size", "sibling:pri;alias:mts,mergesTotalSize;default:false;text-align:right;desc:size merged"),
    ("pri.merges.total_size", "default:false;text-align:right;desc:size merged"),
    ("merges.total_time", "sibling:pri;alias:mtt,mergesTotalTime;default:false;text-align:right;desc:time spent in merges"),
    ("pri.merges.total_time", "default:false;text-align:right;desc:time spent in merges"),
    ("refresh.total", "sibling:pri;alias:rto,refreshTotal;default:false;text-align:right;desc:total refreshes"),
    ("pri.refresh.total", "default:false;text-align:right;desc:total refreshes"),
    ("refresh.time", "sibling:pri;alias:rti,refreshTime;default:false;text-align:right;desc:time spent in refreshes"),
    ("pri.refresh.time", "default:false;text-align:right;desc:time spent in refreshes"),
    ("refresh.external_total", "sibling:pri;alias:rto,refreshTotal;default:false;text-align:right;desc:total external refreshes"),
    ("pri.refresh.external_total", "default:false;text-align:right;desc:total external refreshes"),
    ("refresh.external_time", "sibling:pri;alias:rti,refreshTime;default:false;text-align:right;desc:time spent in external refreshes"),
    ("pri.refresh.external_time", "default:false;text-align:right;desc:time spent in external refreshes"),
    ("refresh.listeners", "sibling:pri;alias:rli,refreshListeners;default:false;text-align:right;desc:number of pending refresh listeners"),
    ("pri.refresh.listeners", "default:false;text-align:right;desc:number of pending refresh listeners"),
    ("search.fetch_current", "sibling:pri;alias:sfc,searchFetchCurrent;default:false;text-align:right;desc:current fetch phase ops"),
    ("pri.search.fetch_current", "default:false;text-align:right;desc:current fetch phase ops"),
    ("search.fetch_time", "sibling:pri;alias:sfti,searchFetchTime;default:false;text-align:right;desc:time spent in fetch phase"),
    ("pri.search.fetch_time", "default:false;text-align:right;desc:time spent in fetch phase"),
    ("search.fetch_total", "sibling:pri;alias:sfto,searchFetchTotal;default:false;text-align:right;desc:total fetch ops"),
    ("pri.search.fetch_total", "default:false;text-align:right;desc:total fetch ops"),
    ("search.open_contexts", "sibling:pri;alias:so,searchOpenContexts;default:false;text-align:right;desc:open search contexts"),
    ("pri.search.open_contexts", "default:false;text-align:right;desc:open search contexts"),
    ("search.query_current", "sibling:pri;alias:sqc,searchQueryCurrent;default:false;text-align:right;desc:current query phase ops"),
    ("pri.search.query_current", "default:false;text-align:right;desc:current query phase ops"),
    ("search.query_time", "sibling:pri;alias:sqti,searchQueryTime;default:false;text-align:right;desc:time spent in query phase"),
    ("pri.search.query_time", "default:false;text-align:right;desc:time spent in query phase"),
    ("search.query_total", "sibling:pri;alias:sqto,searchQueryTotal;default:false;text-align:right;desc:total query phase ops"),
    ("pri.search.query_total", "default:false;text-align:right;desc:total query phase ops"),
    ("search.scroll_current", "sibling:pri;alias:scc,searchScrollCurrent;default:false;text-align:right;desc:open scroll contexts"),
    ("pri.search.scroll_current", "default:false;text-align:right;desc:open scroll contexts"),
    ("search.scroll_time", "sibling:pri;alias:scti,searchScrollTime;default:false;text-align:right;desc:time scroll contexts held open"),
    ("pri.search.scroll_time", "default:false;text-align:right;desc:time scroll contexts held open"),
    ("search.scroll_total", "sibling:pri;alias:scto,searchScrollTotal;default:false;text-align:right;desc:completed scroll contexts"),
    ("pri.search.scroll_total", "default:false;text-align:right;desc:completed scroll contexts"),
    ("segments.count", "sibling:pri;alias:sc,segmentsCount;default:false;text-align:right;desc:number of segments"),
    ("pri.segments.count", "default:false;text-align:right;desc:number of segments"),
    ("segments.memory", "sibling:pri;alias:sm,segmentsMemory;default:false;text-align:right;desc:memory used by segments"),
    ("pri.segments.memory", "default:false;text-align:right;desc:memory used by segments"),
    ("segments.index_writer_memory", "sibling:pri;alias:siwm,segmentsIndexWriterMemory;default:false;text-align:right;desc:memory used by index writer"),
    ("pri.segments.index_writer_memory", "default:false;text-align:right;desc:memory used by index writer"),
    ("segments.version_map_memory", "sibling:pri;alias:svmm,segmentsVersionMapMemory;default:false;text-align:right;desc:memory used by version map"),
    ("pri.segments.version_map_memory", "default:false;text-align:right;desc:memory used by version map"),
    ("segments.fixed_bitset_memory", "sibling:pri;alias:sfbm,fixedBitsetMemory;default:false;text-align:right;desc:memory used by fixed bit sets for nested object field types and type filters for types referred in _parent fields"),
    ("pri.segments.fixed_bitset_memory", "default:false;text-align:right;desc:memory used by fixed bit sets for nested object field types and type filters for types referred in _parent fields"),
    ("warmer.current", "sibling:pri;alias:wc,warmerCurrent;default:false;text-align:right;desc:current warmer ops"),
    ("pri.warmer.current", "default:false;text-align:right;desc:current warmer ops"),
    ("warmer.total", "sibling:pri;alias:wto,warmerTotal;default:false;text-align:right;desc:total warmer ops"),
    ("pri.warmer.total", "default:false;text-align:right;desc:total warmer ops"),
    ("warmer.total_time", "sibling:pri;alias:wtt,warmerTotalTime;default:false;text-align:right;desc:time spent in warmers"),
    ("pri.warmer.total_time", "default:false;text-align:right;desc:time spent in warmers"),
    ("suggest.current", "sibling:pri;alias:suc,suggestCurrent;default:false;text-align:right;desc:number of current suggest ops"),
    ("pri.suggest.current", "default:false;text-align:right;desc:number of current suggest ops"),
    ("suggest.time", "sibling:pri;alias:suti,suggestTime;default:false;text-align:right;desc:time spend in suggest"),
    ("pri.suggest.time", "default:false;text-align:right;desc:time spend in suggest"),
    ("suggest.total", "sibling:pri;alias:suto,suggestTotal;default:false;text-align:right;desc:number of suggest ops"),
    ("pri.suggest.total", "default:false;text-align:right;desc:number of suggest ops"),
    ("memory.total", "sibling:pri;alias:tm,memoryTotal;default:false;text-align:right;desc:total used memory"),
    ("pri.memory.total", "default:false;text-align:right;desc:total user memory"),
    ("bulk.total_operations", "sibling:pri;alias:bto,bulkTotalOperation;default:false;text-align:right;desc:number of bulk shard ops"),
    ("pri.bulk.total_operations", "default:false;text-align:right;desc:number of bulk shard ops"),
    ("bulk.total_time", "sibling:pri;alias:btti,bulkTotalTime;default:false;text-align:right;desc:time spend in shard bulk"),
    ("pri.bulk.total_time", "default:false;text-align:right;desc:time spend in shard bulk"),
    ("bulk.total_size_in_bytes", "sibling:pri;alias:btsi,bulkTotalSizeInBytes;default:false;text-align:right;desc:total size in bytes of shard bulk"),
    ("pri.bulk.total_size_in_bytes", "default:false;text-align:right;desc:total size in bytes of shard bulk"),
    ("bulk.avg_time", "sibling:pri;alias:bati,bulkAvgTime;default:false;text-align:right;desc:average time spend in shard bulk"),
    ("pri.bulk.avg_time", "default:false;text-align:right;desc:average time spend in shard bulk"),
    ("bulk.avg_size_in_bytes", "sibling:pri;alias:basi,bulkAvgSizeInBytes;default:false;text-align:right;desc:average size in bytes of shard bulk"),
    ("pri.bulk.avg_size_in_bytes", "default:false;text-align:right;desc:average size in bytes of shard bulk"),
    ("dense_vector.value_count", "sibling:pri;alias:dvc,denseVectorCount;default:false;text-align:right;desc:total count of indexed dense vector"),
    ("pri.dense_vector.value_count", "default:false;text-align:right;desc:total count of indexed dense vector"),
    ("sparse_vector.value_count", "sibling:pri;alias:svc,sparseVectorCount;default:false;text-align:right;desc:total count of indexed sparse vectors"),
    ("pri.sparse_vector.value_count", "default:false;text-align:right;desc:total count of indexed sparse vectors"),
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

/// ClusterHealthStatus.fromString
fn health_status(s: &str) -> Result<&'static str, EsException> {
    for status in ["green", "yellow", "red"] {
        if s.eq_ignore_ascii_case(status) {
            return Ok(status);
        }
    }
    Err(EsException::illegal_argument(format!("unknown cluster health status [{s}]")))
}

fn setting<'a>(settings: &'a crate::settings_xcontent::Settings, key: &str) -> Option<&'a str> {
    match settings.get(key) {
        Some(SettingValue::Str(s)) => Some(s.as_str()),
        _ => None,
    }
}

pub(crate) fn bytes(v: Option<i64>) -> Value {
    v.map_or(Value::Null, Value::Bytes)
}

pub(crate) fn millis(v: Option<i64>) -> Value {
    v.map_or(Value::Null, Value::millis)
}

pub(crate) fn long(v: Option<i64>) -> Value {
    v.map_or(Value::Null, Value::Long)
}

/// CommonStats.getTotalMemory: field data, query cache, index writer and
/// version map memory.
fn total_memory(s: &CommonStats) -> Value {
    let mut size = 0;
    if let Some(f) = &s.field_data {
        size += f.memory_size;
    }
    if let Some(q) = &s.query_cache {
        size += q.ram_bytes_used;
    }
    if let Some(g) = &s.segments {
        size += g.index_writer_memory_in_bytes + g.version_map_memory_in_bytes;
    }
    Value::Bytes(size)
}

/// The statistic a column after the store sizes shows (the name without
/// its `pri.` prefix), of the total or of the primaries' stats: the value
/// of its getter, null when the stats lack its section.
pub(crate) fn stat_cell(column: &str, s: &CommonStats) -> Value {
    match column {
        "completion.size" => bytes(s.completion.as_ref().map(|c| c.size_in_bytes)),
        "fielddata.memory_size" => bytes(s.field_data.as_ref().map(|f| f.memory_size)),
        "fielddata.evictions" => long(s.field_data.as_ref().map(|f| f.evictions)),
        "query_cache.memory_size" => bytes(s.query_cache.as_ref().map(|q| q.ram_bytes_used)),
        "query_cache.evictions" => long(s.query_cache.as_ref().map(|q| q.cache_count - q.cache_size)),
        "request_cache.memory_size" => bytes(s.request_cache.as_ref().map(|r| r.memory_size)),
        "request_cache.evictions" => long(s.request_cache.as_ref().map(|r| r.evictions)),
        "request_cache.hit_count" => long(s.request_cache.as_ref().map(|r| r.hit_count)),
        "request_cache.miss_count" => long(s.request_cache.as_ref().map(|r| r.miss_count)),
        "flush.total" => long(s.flush.as_ref().map(|f| f.total)),
        "flush.total_time" => millis(s.flush.as_ref().map(|f| f.total_time_in_millis)),
        "get.current" => long(s.get.as_ref().map(|g| g.current)),
        "get.time" => millis(s.get.as_ref().map(|g| g.exists_time_in_millis + g.missing_time_in_millis)),
        "get.total" => long(s.get.as_ref().map(|g| g.exists_count + g.missing_count)),
        "get.exists_time" => millis(s.get.as_ref().map(|g| g.exists_time_in_millis)),
        "get.exists_total" => long(s.get.as_ref().map(|g| g.exists_count)),
        "get.missing_time" => millis(s.get.as_ref().map(|g| g.missing_time_in_millis)),
        "get.missing_total" => long(s.get.as_ref().map(|g| g.missing_count)),
        "indexing.delete_current" => long(s.indexing.as_ref().map(|i| i.total.delete_current)),
        "indexing.delete_time" => millis(s.indexing.as_ref().map(|i| i.total.delete_time_in_millis)),
        "indexing.delete_total" => long(s.indexing.as_ref().map(|i| i.total.delete_count)),
        "indexing.index_current" => long(s.indexing.as_ref().map(|i| i.total.index_current)),
        "indexing.index_time" => millis(s.indexing.as_ref().map(|i| i.total.index_time_in_millis)),
        "indexing.index_total" => long(s.indexing.as_ref().map(|i| i.total.index_count)),
        "indexing.index_failed" => long(s.indexing.as_ref().map(|i| i.total.index_failed_count)),
        "indexing.index_failed_due_to_version_conflict" => long(s.indexing.as_ref().map(|i| i.total.index_failed_due_to_version_conflict_count)),
        "merges.current" => long(s.merge.as_ref().map(|m| m.current)),
        "merges.current_docs" => long(s.merge.as_ref().map(|m| m.current_num_docs)),
        "merges.current_size" => bytes(s.merge.as_ref().map(|m| m.current_size_in_bytes)),
        "merges.total" => long(s.merge.as_ref().map(|m| m.total)),
        "merges.total_docs" => long(s.merge.as_ref().map(|m| m.total_num_docs)),
        "merges.total_size" => bytes(s.merge.as_ref().map(|m| m.total_size_in_bytes)),
        "merges.total_time" => millis(s.merge.as_ref().map(|m| m.total_time_in_millis)),
        "refresh.total" => long(s.refresh.as_ref().map(|r| r.total)),
        "refresh.time" => millis(s.refresh.as_ref().map(|r| r.total_time_in_millis)),
        "refresh.external_total" => long(s.refresh.as_ref().map(|r| r.external_total)),
        "refresh.external_time" => millis(s.refresh.as_ref().map(|r| r.external_total_time_in_millis)),
        "refresh.listeners" => s.refresh.as_ref().map_or(Value::Null, |r| Value::Int(r.listeners)),
        "search.fetch_current" => long(s.search.as_ref().map(|x| x.total.fetch_current)),
        "search.fetch_time" => millis(s.search.as_ref().map(|x| x.total.fetch_time_in_millis)),
        "search.fetch_total" => long(s.search.as_ref().map(|x| x.total.fetch_count)),
        "search.open_contexts" => long(s.search.as_ref().map(|x| x.open_contexts)),
        "search.query_current" => long(s.search.as_ref().map(|x| x.total.query_current)),
        "search.query_time" => millis(s.search.as_ref().map(|x| x.total.query_time_in_millis)),
        "search.query_total" => long(s.search.as_ref().map(|x| x.total.query_count)),
        "search.scroll_current" => long(s.search.as_ref().map(|x| x.total.scroll_current)),
        "search.scroll_time" => millis(s.search.as_ref().map(|x| x.total.scroll_time_in_millis)),
        "search.scroll_total" => long(s.search.as_ref().map(|x| x.total.scroll_count)),
        "segments.count" => long(s.segments.as_ref().map(|g| g.count)),
        // ByteSizeValue.ZERO since Lucene stopped reporting it
        "segments.memory" => bytes(s.segments.as_ref().map(|_| 0)),
        "segments.index_writer_memory" => bytes(s.segments.as_ref().map(|g| g.index_writer_memory_in_bytes)),
        "segments.version_map_memory" => bytes(s.segments.as_ref().map(|g| g.version_map_memory_in_bytes)),
        "segments.fixed_bitset_memory" => bytes(s.segments.as_ref().map(|g| g.bitset_memory_in_bytes)),
        "warmer.current" => long(s.warmer.as_ref().map(|w| w.current)),
        "warmer.total" => long(s.warmer.as_ref().map(|w| w.total)),
        "warmer.total_time" => millis(s.warmer.as_ref().map(|w| w.total_time_in_millis)),
        "suggest.current" => long(s.search.as_ref().map(|x| x.total.suggest_current)),
        "suggest.time" => millis(s.search.as_ref().map(|x| x.total.suggest_time_in_millis)),
        "suggest.total" => long(s.search.as_ref().map(|x| x.total.suggest_count)),
        "memory.total" => total_memory(s),
        "bulk.total_operations" => long(s.bulk.as_ref().map(|b| b.total_operations)),
        "bulk.total_time" => millis(s.bulk.as_ref().map(|b| b.total_time_in_millis)),
        "bulk.total_size_in_bytes" => long(s.bulk.as_ref().map(|b| b.total_size_in_bytes)),
        "bulk.avg_time" => millis(s.bulk.as_ref().map(|b| b.avg_time_in_millis)),
        "bulk.avg_size_in_bytes" => long(s.bulk.as_ref().map(|b| b.avg_size_in_bytes)),
        "dense_vector.value_count" => long(s.dense_vector_stats.as_ref().map(|d| d.value_count)),
        "sparse_vector.value_count" => long(s.sparse_vector_stats.as_ref().map(|d| d.value_count)),
        _ => unreachable!("no statistic column [{column}]"),
    }
}


/// RestIndicesAction: GET /_cat/indices[/{index}]
pub fn cat_indices(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    cat_request(req, table_with_header, |req| {
        let expressions = split_string_by_comma(&req.param("index").unwrap_or_default());
        let options = IndicesOptions::from_request(req, STRICT_EXPAND)?;
        let _master_timeout = req.param_as_time("master_timeout")?;
        let include_unloaded_segments = req.param_as_bool("include_unloaded_segments", false)?;
        // read while the table is built
        let health_param = req.param("health");
        req.finish_prepare()?;

        // the get-settings request decides the indices: its concrete
        // indices, METADATA_READ blocks, and its HashMap's order
        // (Maps.newHashMapWithExpectedSize)
        let project = Project::from_node(node)?;
        let names = concrete_index_names(&project, options, true, &expressions)?;
        project.check_blocks(BlockLevel::MetadataRead, &names)?;
        let expected = names.len();
        let capacity = if expected < 2 { expected + 1 } else { (expected as f32 / 0.75 + 1.0) as usize };
        let mut order = JavaHashSet::with_capacity(capacity);
        for name in &names {
            order.insert(name);
        }

        let health_filter = health_param.as_deref().map(health_status).transpose()?;
        // the indices stats sub-request's copies on the nodes that joined
        // this one (lenientExpandHidden, every statistic)
        let mut flags = CommonStatsFlags::all();
        flags.include_unloaded_segments = include_unloaded_segments;
        let (remote, _) = crate::indices_stats::remote_shard_stats(
            node,
            &names,
            &expressions,
            IndicesOptions::LENIENT_EXPAND_OPEN_CLOSED_HIDDEN,
            &flags,
        )?;
        let mut table = table_with_header(req);
        let indices = node.indices_service()?;
        for name in order.iter() {
            let meta = &project.indices[name];
            // the cluster state sub-request with indices puts a data
            // stream's backing indices only (TransportClusterStateAction
            // .buildResponse): a failure store index named or matched has
            // no metadata there and is skipped
            if !expressions.is_empty()
                && meta.data_stream.as_ref().and_then(|ds| project.data_streams.get(ds)).is_some_and(|ds| ds.failure_indices.iter().any(|f| f == name))
            {
                continue;
            }
            let Some(svc) = indices.get(name) else {
                return Err(EsException::not_supported(format!(
                    "statistics of index [{name}], served read-only from its directory, are not supported yet"
                )));
            };
            // ClusterIndexHealth: the primaries unless they are
            // unassigned, the replicas started on other nodes
            let health = svc.health();
            if health_filter.is_some_and(|f| f != health) {
                continue;
            }
            // the stats of an open index (a closed one reports none)
            let (primaries, total) = if !meta.open {
                (CommonStats::default(), CommonStats::default())
            } else {
                let shards = svc.shard_stats(&CommonStatsFlags::all())?;
                let (mut primaries, mut total) = (CommonStats::default(), CommonStats::default());
                let remote = remote.iter().filter(|(uuid, _, _)| uuid == svc.uuid()).map(|(_, shard, s)| (*shard, s));
                for (_, s) in shards.iter().map(|(shard, s)| (*shard, s)).chain(remote) {
                    if s.shard_routing.primary {
                        primaries.add(&s.common_stats);
                    }
                    total.add(&s.common_stats);
                }
                (primaries, total)
            };
            let int_setting = |key: &str| setting(&meta.settings, key).and_then(|v| v.parse::<i32>().ok()).map_or(Value::Null, Value::Int);
            let creation_date: i64 = setting(&meta.settings, "index.creation_date").and_then(|v| v.parse().ok()).unwrap_or(-1);

            table.start_row();
            table.add_cell(health);
            table.add_cell(if meta.open { "open" } else { "close" });
            table.add_cell(name);
            table.add_cell(meta.uuid.as_str());
            table.add_cell(int_setting("index.number_of_shards"));
            table.add_cell(int_setting("index.number_of_replicas"));
            table.add_cell(long(primaries.docs.as_ref().map(|d| d.count)));
            table.add_cell(long(primaries.docs.as_ref().map(|d| d.deleted)));
            table.add_cell(Value::Long(creation_date));
            // STRICT_DATE_TIME_FORMATTER
            table.add_cell(crate::aggs::format_date_millis(creation_date));
            table.add_cell(bytes(total.store.as_ref().map(|s| s.size_in_bytes)));
            table.add_cell(bytes(primaries.store.as_ref().map(|s| s.size_in_bytes)));
            table.add_cell(bytes(primaries.store.as_ref().map(|s| s.total_data_set_size_in_bytes)));
            for (column, _) in HEADERS[13..].iter().step_by(2) {
                table.add_cell(stat_cell(column, &total));
                table.add_cell(stat_cell(column, &primaries));
            }
            table.end_row();
        }
        build_response(&table, req)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_column_has_a_cell() {
        for pair in HEADERS[13..].chunks(2) {
            assert_eq!(format!("pri.{}", pair[0].0), pair[1].0);
            stat_cell(pair[0].0, &CommonStats::default());
        }
    }
}
