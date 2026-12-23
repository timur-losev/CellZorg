// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/common/settings/IndexScopedSettings.java (BUILT_IN_INDEX_SETTINGS)
//   server/src/main/java/org/elasticsearch/common/settings/AbstractScopedSettings.java (diff)
//   server/src/main/java/org/elasticsearch/common/settings/Setting.java (diff, getRaw, fallback settings)
//   server/src/main/java/org/elasticsearch/index/IndexSettings.java, IndexSortConfig.java (IndexSortConfigDefaults),
//     MergePolicyConfig.java, MergeSchedulerConfig.java, IndexingSlowLog.java, SearchSlowLog.java, IndexModule.java,
//     engine/EngineConfig.java, mapper/MapperService.java, mapper/FieldMapper.java, mapper/Mapper.java,
//     mapper/IgnoredSourceFieldMapper.java, mapper/vectors/DenseVectorFieldMapper.java, store/Store.java,
//     store/FsDirectoryFactory.java, fielddata/IndexFieldDataService.java, codec/bloomfilter (SyntheticIdBloomFilterSettings)
//   server/src/main/java/org/elasticsearch/cluster/metadata/IndexMetadata.java, MetadataIndexStateService.java,
//     DataStreamFailureStoreDefinition.java
//   server/src/main/java/org/elasticsearch/cluster/routing/allocation/** (MaxRetryAllocationDecider,
//     ShardsLimitAllocationDecider, EnableAllocationDecider, DiskThresholdDecider, ExistingShardsAllocator, DataTier)
//   server/src/main/java/org/elasticsearch/cluster/routing/UnassignedInfo.java
//   server/src/main/java/org/elasticsearch/indices/IndicesRequestCache.java, ShardLimitValidator.java
//   modules/data-streams/src/main/java/org/elasticsearch/datastreams/DataStreamsPlugin.java (index.look_ahead_time,
//     index.look_back_time), lifecycle/DataStreamLifecycleService.java (DLM_CREATED_SETTING)
//   modules/percolator/src/main/java/org/elasticsearch/percolator/PercolatorFieldMapper.java
//     (INDEX_MAP_UNMAPPED_FIELDS_AS_TEXT_SETTING)
//
// The index settings this node registers and their defaults, for the
// `include_defaults` of the get settings and get index APIs:
// IndexScopedSettings.diff(index settings, Settings.EMPTY) - every
// registered key setting the index does not hold, with Setting.getRaw of the
// index's settings (a default that depends on other settings reads the
// index's). Affix and group settings (index.routing.allocation.include.*,
// index.analysis.*, index.similarity.*) add nothing; the filtered
// index.mapping.retains_unmapped_fields is left out (SettingsFilter). The
// registry is the server's built-in index settings and those of the modules
// this node ports; settings that x-pack plugins register are not (DIVERGENCES).

use std::collections::BTreeMap;

use es_codec::index_metadata::SettingValue;

use crate::settings::{self, IndexMode};

/// IndexSortConfigDefaults.SortDefault: fields, order, mode and missing.
type SortDefault = [&'static [&'static str]; 4];

const NO_SORT: SortDefault = [&[], &[], &[], &[]];
const TIME_SERIES_SORT: SortDefault = [&["_tsid", "@timestamp"], &["asc", "desc"], &["min", "max"], &["_last", "_last"]];
const TIMESTAMP_SORT: SortDefault = [&["@timestamp"], &["desc"], &["max"], &["_last"]];
const HOSTNAME_TIMESTAMP_SORT: SortDefault =
    [&["host.name", "@timestamp"], &["asc", "desc"], &["min", "max"], &["_last", "_last"]];
const MESSAGE_PATTERN_TIMESTAMP_SORT: SortDefault =
    [&["message.template_id", "@timestamp"], &["asc", "desc"], &["min", "max"], &["_last", "_last"]];
const HOSTNAME_MESSAGE_PATTERN_TIMESTAMP_SORT: SortDefault = [
    &["host.name", "message.template_id", "@timestamp"],
    &["asc", "asc", "desc"],
    &["min", "min", "max"],
    &["_last", "_last", "_last"],
];
const HOSTNAME_TIMESTAMP_BWC_SORT: SortDefault =
    [&["host.name", "@timestamp"], &["asc", "asc"], &["min", "min"], &["_last", "_last"]];

/// IndexVersions.LOGSB_OPTIONAL_SORTING_ON_HOST_NAME and its backport
const LOGSB_OPTIONAL_SORTING_ON_HOST_NAME: i32 = 9_006_000;
const LOGSB_OPTIONAL_SORTING_ON_HOST_NAME_BACKPORT: i32 = 8_525_000;
/// IndexVersions.UPGRADE_TO_LUCENE_10_0_0
const UPGRADE_TO_LUCENE_10_0_0: i32 = 9_000_000;

/// The index's settings as Setting.get reads them: a string, or a list's
/// elements joined by commas (Settings.get of a list key).
struct View<'a> {
    settings: &'a BTreeMap<String, SettingValue>,
}

impl View<'_> {
    fn get(&self, key: &str) -> Option<String> {
        match self.settings.get(key)? {
            SettingValue::Str(s) => Some(s.clone()),
            SettingValue::List(l) => Some(l.join(",")),
        }
    }

    fn list(&self, key: &str) -> Option<Vec<String>> {
        match self.settings.get(key)? {
            SettingValue::Str(s) => Some(s.split(',').map(|p| p.trim().to_string()).collect()),
            SettingValue::List(l) => Some(l.clone()),
        }
    }

    fn version(&self) -> i32 {
        self.get("index.version.created")
            .and_then(|v| v.parse::<i32>().ok())
            .unwrap_or(es_codec::index_metadata::INDEX_VERSION_CURRENT)
    }

    /// IndexSortConfigDefaults.getSortDefault: by the index mode read
    /// without its validator (the mode's own validation reads these
    /// defaults).
    fn sort_default(&self) -> SortDefault {
        if self.settings.is_empty() {
            return NO_SORT;
        }
        let mode = self.get(settings::INDEX_MODE).map(|m| m.to_lowercase());
        match mode.as_deref() {
            Some("time_series") => TIME_SERIES_SORT,
            Some("logsdb") | Some("logsdb_columnar") => {
                let version = self.version();
                if version >= LOGSB_OPTIONAL_SORTING_ON_HOST_NAME
                    || (LOGSB_OPTIONAL_SORTING_ON_HOST_NAME_BACKPORT..UPGRADE_TO_LUCENE_10_0_0).contains(&version)
                {
                    // Settings.getAsBoolean(key, false)
                    let flag = |key: &str| self.get(key).is_some_and(|v| v == "true");
                    match (flag("index.logsdb.sort_on_host_name"), flag("index.logsdb.sort_on_message_template")) {
                        (true, true) => HOSTNAME_MESSAGE_PATTERN_TIMESTAMP_SORT,
                        (true, false) => HOSTNAME_TIMESTAMP_SORT,
                        (false, true) => MESSAGE_PATTERN_TIMESTAMP_SORT,
                        (false, false) => TIMESTAMP_SORT,
                    }
                } else {
                    HOSTNAME_TIMESTAMP_BWC_SORT
                }
            }
            _ => NO_SORT,
        }
    }
}

fn list(values: &[&str]) -> SettingValue {
    SettingValue::List(values.iter().map(|v| v.to_string()).collect())
}

fn boolean(b: bool) -> SettingValue {
    SettingValue::Str(b.to_string())
}

/// The server's built-in key settings and the ported modules' with the
/// raw defaults they take over `settings` (Setting.getRaw), in no order.
fn registered(settings: &BTreeMap<String, SettingValue>, processors: usize) -> Vec<(&'static str, SettingValue)> {
    let view = View { settings };
    let get = |key: &str| view.get(key);
    let mode = settings::settings_index_mode(&get);
    let s = |v: &str| SettingValue::Str(v.to_string());
    let mut out: Vec<(&'static str, SettingValue)> = Vec::new();
    // settings whose default is one constant
    const CONSTANT: &[(&str, &str)] = &[
        // ExistingShardsAllocator.EXISTING_SHARDS_ALLOCATOR_SETTING (GatewayAllocator.ALLOCATOR_NAME)
        ("index.allocation.existing_shards_allocator", "gateway_allocator"),
        ("index.allocation.max_retries", "5"),
        ("index.analyze.max_char_count", "1000000"),
        ("index.analyze.max_token_count", "10000"),
        // AutoExpandReplicas.SETTING
        ("index.auto_expand_replicas", "false"),
        // IndexMetadata.APIBlock settings
        ("index.blocks.metadata", "false"),
        ("index.blocks.read", "false"),
        ("index.blocks.read_only", "false"),
        ("index.blocks.read_only_allow_delete", "false"),
        ("index.blocks.write", "false"),
        ("index.bloom_filter_for_id_field.enabled", "true"),
        ("index.compound_format", "1gb"),
        ("index.data_path", ""),
        ("index.default_pipeline", "_none"),
        // Build.current().isSnapshot() || SliceIndexing.SLICE_FEATURE_FLAG:
        // false in a release build
        ("index.dense_vector.experimental_features", "false"),
        // DEFAULT_HNSW_EARLY_TERMINATION and DEFAULT_TO_ACORN_HNSW_FILTER_HEURISTIC
        // precede the versions this node creates
        ("index.dense_vector.hnsw_enable_early_termination", "true"),
        ("index.dense_vector.hnsw_filter_heuristic", "ACORN"),
        // Float.toString(PostFilterKnnQuery.DEFAULT_POST_FILTERING_THRESHOLD)
        ("index.dense_vector.post_filter_selectivity_threshold", "0.7"),
        ("index.dimensions_tsid_strategy_enabled", "true"),
        // DataStreamLifecycleService.DLM_CREATED_SETTING (modules/data-streams)
        ("index.dlm.frozen.created", "false"),
        ("index.downsample.interval", ""),
        ("index.downsample.origin.name", ""),
        ("index.downsample.origin.uuid", ""),
        ("index.downsample.sampling_method", ""),
        ("index.downsample.source.name", ""),
        ("index.downsample.source.uuid", ""),
        // DownsampleTaskStatus.UNKNOWN.toString()
        ("index.downsample.status", "unknown"),
        ("index.failure_store.version", "0"),
        ("index.fast_refresh", "false"),
        ("index.fielddata.cache", "node"),
        ("index.final_pipeline", "_none"),
        ("index.flush_after_merge", "512mb"),
        ("index.force_memory_term_dictionary", "false"),
        ("index.format", "0"),
        ("index.gc_deletes", "60s"),
        ("index.hidden", "false"),
        ("index.highlight.max_analyzed_offset", "1000000"),
        ("index.highlight.max_number_of_fragments", "10000"),
        ("index.highlight.weight_matches_mode.enabled", "true"),
        ("index.indexing.slowlog.include.user", "false"),
        ("index.indexing.slowlog.level", ""),
        ("index.indexing.slowlog.reformat", "true"),
        ("index.indexing.slowlog.source", "1000"),
        ("index.indexing.slowlog.threshold.index.debug", "-1"),
        ("index.indexing.slowlog.threshold.index.info", "-1"),
        ("index.indexing.slowlog.threshold.index.trace", "-1"),
        ("index.indexing.slowlog.threshold.index.warn", "-1"),
        ("index.lifecycle.origination_date", "-1"),
        ("index.lifecycle.parse_origination_date", "false"),
        ("index.lifecycle.prefer_ilm", "true"),
        ("index.load_fixed_bitset_filters_eagerly", "true"),
        ("index.logsdb.add_host_name_field", "false"),
        ("index.logsdb.route_on_sort_fields", "false"),
        ("index.logsdb.sort_on_host_name", "false"),
        ("index.logsdb.sort_on_message_template", "false"),
        // DataStreamsPlugin.LOOK_AHEAD_TIME (LOOK_AHEAD_TIME_DEFAULT minutes)
        // and LOOK_BACK_TIME (modules/data-streams)
        ("index.look_ahead_time", "9m"),
        ("index.look_back_time", "2h"),
        ("index.mapper.dynamic", "true"),
        ("index.mapping.array_objects.limit", "50000"),
        // FieldMapper.COERCE_SETTING, the registered one (NumberFieldMapper
        // reads a setting of the same key defaulting to true)
        ("index.mapping.coerce", "false"),
        ("index.mapping.combine_dynamic_updates", "false"),
        ("index.mapping.depth.limit", "20"),
        ("index.mapping.dimension_fields.limit", "32768"),
        ("index.mapping.doc_values.multi_value", "true"),
        ("index.mapping.doc_values.nullability", "true"),
        // DocValuesParameter.Values.OnFailure.FAIL.toString()
        ("index.mapping.doc_values.on_failure", "fail"),
        ("index.mapping.empty_keyword_string_as_null", "false"),
        ("index.mapping.field_name_length.ignore_dynamic_beyond_limit", "false"),
        // Long.MAX_VALUE
        ("index.mapping.field_name_length.limit", "9223372036854775807"),
        ("index.mapping.flattened.store_root_doc_values", "false"),
        ("index.mapping.flattened_unmapped_fields.enabled", "false"),
        // DEFAULT_NESTED_FIELDS_LIMIT and DEFAULT_NESTED_PARENTS_LIMIT
        // (NESTED_PATH_LIMIT precedes the versions this node creates)
        ("index.mapping.nested_fields.limit", "100"),
        ("index.mapping.nested_objects.limit", "10000"),
        ("index.mapping.nested_parents.limit", "50"),
        ("index.mapping.non_indexed_field.max_value_length", "1mb"),
        ("index.mapping.semantic_text.use_legacy_format", "false"),
        ("index.mapping.synthetic_source.skip_ignored_source_read", "false"),
        ("index.mapping.synthetic_source.skip_ignored_source_write", "false"),
        ("index.mapping.total_fields.limit", "1000"),
        ("index.max_adjacency_matrix_filters", "100"),
        ("index.max_docvalue_fields_search", "100"),
        ("index.max_inner_result_window", "100"),
        ("index.max_ngram_diff", "1"),
        ("index.max_refresh_listeners", "1000"),
        ("index.max_regex_length", "1000"),
        ("index.max_result_window", "10000"),
        ("index.max_script_fields", "32"),
        ("index.max_shingle_diff", "3"),
        ("index.max_slices_per_scroll", "1024"),
        ("index.max_terms_count", "65536"),
        // Build.current().isSnapshot(): false in a release build
        ("index.merge.intra_merge_parallelism_enabled", "false"),
        ("index.merge.policy.deletes_pct_allowed", "20.0"),
        ("index.merge.policy.expunge_deletes_allowed", "10.0"),
        ("index.merge.policy.floor_segment", "16mb"),
        ("index.merge.policy.max_merge_at_once", "16"),
        ("index.merge.policy.max_merge_at_once_explicit", "30"),
        ("index.merge.policy.max_merged_segment", "0b"),
        ("index.merge.policy.merge_factor", "32"),
        ("index.merge.policy.segments_per_tier", "8.0"),
        ("index.merge.policy.type", "UNSET"),
        ("index.merge.scheduler.auto_throttle", "true"),
        ("index.mode", "standard"),
        ("index.number_of_replicas", "1"),
        ("index.number_of_shards", "1"),
        ("index.optimize_auto_generated_id", "true"),
        // PercolatorFieldMapper.INDEX_MAP_UNMAPPED_FIELDS_AS_TEXT_SETTING (modules/percolator)
        ("index.percolator.map_unmapped_fields_as_text", "false"),
        ("index.priority", "1"),
        ("index.query.parse.allow_unmapped_fields", "true"),
        ("index.query_string.lenient", "false"),
        ("index.recovery.type", ""),
        // the stateless allocator's defaults aside
        ("index.refresh_interval", "1s"),
        ("index.requests.cache.enable", "true"),
        ("index.rollup.source.name", ""),
        ("index.rollup.source.uuid", ""),
        // DataTierSettingValidator.getDefaultTierPreference: not a partial
        // searchable snapshot
        ("index.routing.allocation.include._tier_preference", ""),
        ("index.routing.allocation.disk.watermark.ignore", "false"),
        ("index.routing.allocation.enable", "all"),
        ("index.routing.allocation.total_shards_per_node", "-1"),
        ("index.routing.rebalance.enable", "all"),
        ("index.routing_partition_size", "1"),
        ("index.search.idle.after", "30s"),
        ("index.search.slowlog.include.user", "false"),
        ("index.search.slowlog.level", ""),
        ("index.search.slowlog.threshold.fetch.debug", "-1"),
        ("index.search.slowlog.threshold.fetch.info", "-1"),
        ("index.search.slowlog.threshold.fetch.trace", "-1"),
        ("index.search.slowlog.threshold.fetch.warn", "-1"),
        ("index.search.slowlog.threshold.query.debug", "-1"),
        ("index.search.slowlog.threshold.query.info", "-1"),
        ("index.search.slowlog.threshold.query.trace", "-1"),
        ("index.search.slowlog.threshold.query.warn", "-1"),
        ("index.shard.check_on_startup", "false"),
        // ShardLimitValidator.NORMAL_GROUP
        ("index.shard_limit.group", "normal"),
        ("index.slice.enabled", "false"),
        ("index.soft_deletes.enabled", "true"),
        ("index.soft_deletes.retention.operations", "0"),
        ("index.soft_deletes.retention_lease.period", "12h"),
        ("index.store.fs.directio_async_prefetch_limit", "64"),
        ("index.store.fs.fs_lock", "native"),
        ("index.store.stats_refresh_interval", "10s"),
        ("index.store.type", ""),
        // SyntheticIdBloomFilterSettings (ES94BloomFilterDocValuesFormat's defaults)
        ("index.synthetic_id.bloom_filter.high_bits_per_doc", "128.0"),
        ("index.synthetic_id.bloom_filter.large_segment_min_docs", "320000"),
        ("index.synthetic_id.bloom_filter.low_bits_per_doc", "24.0"),
        ("index.synthetic_id.bloom_filter.max_size", "8mb"),
        ("index.synthetic_id.bloom_filter.num_hash_functions", "4"),
        ("index.synthetic_id.bloom_filter.optimized_merge", "true"),
        ("index.synthetic_id.bloom_filter.small_segment_max_docs", "160000"),
        ("index.time_series.batch_indexing", "false"),
        // Instant.toString of DateUtils.MAX_MILLIS_BEFORE_9999 and
        // MAX_MILLIS_BEFORE_MINUS_9999
        ("index.time_series.end_time", "9999-12-31T23:59:59.999Z"),
        ("index.time_series.es87tsdb_codec.enabled", "true"),
        ("index.time_series.start_time", "-9999-01-01T00:00:00Z"),
        ("index.time_series.temporality_field", ""),
        // Translog.Durability.REQUEST.toString()
        ("index.translog.durability", "REQUEST"),
        ("index.translog.flush_threshold_age", "1m"),
        ("index.translog.flush_threshold_size", "10gb"),
        ("index.translog.generation_threshold_size", "64mb"),
        ("index.translog.retention.age", "-1"),
        ("index.translog.retention.size", "-1"),
        ("index.translog.sync_interval", "5s"),
        // the stateless allocator's default aside
        ("index.unassigned.node_left.delayed_timeout", "1m"),
        ("index.use_time_series_doc_values_format_large_binary_block_size", "true"),
        // IndexVersions.ZERO
        ("index.version.created", "0"),
        ("index.verified_before_close", "false"),
        ("index.verified_read_only", "false"),
        ("index.warmer.enabled", "true"),
        ("index.write.wait_for_active_shards", "1"),
    ];
    for (key, value) in CONSTANT {
        out.push((key, s(value)));
    }
    // stringListSetting without a default list: the empty list
    for key in ["index.dimensions", "index.routing_path", "index.store.preload"] {
        out.push((key, list(&[])));
    }
    out.push(("index.query.default_field", list(&["*"])));

    // fallback settings: the raw value of the setting they fall back to
    let fallback = |key: &str, default: &str| s(&get(key).unwrap_or_else(|| default.to_string()));
    out.push(("index.number_of_routing_shards", fallback("index.number_of_shards", "1")));
    out.push(("index.max_rescore_window", fallback("index.max_result_window", "10000")));
    out.push(("index.version.compatibility", fallback("index.version.created", "0")));

    // MergeSchedulerConfig: half the processors the JVM sees, at least one;
    // the merge count five more than the thread count
    let threads = get("index.merge.scheduler.max_thread_count")
        .and_then(|t| t.parse::<i64>().ok())
        .unwrap_or_else(|| (processors / 2).max(1) as i64);
    out.push(("index.merge.scheduler.max_thread_count", s(&(processors / 2).max(1).to_string())));
    out.push(("index.merge.scheduler.max_merge_count", s(&(threads + 5).to_string())));

    // the defaults the index mode and version give
    out.push(("index.codec", s(if mode.default_codec_best_compression() { "best_compression" } else { "default" })));
    // IndexModule.INDEX_QUERY_CACHE_ENABLED_SETTING: off for columnar and
    // logsdb_columnar (read as the raw index.mode text)
    let raw_mode = get(settings::INDEX_MODE);
    out.push((
        "index.queries.cache.enabled",
        boolean(raw_mode.as_deref() != Some("columnar") && raw_mode.as_deref() != Some("logsdb_columnar")),
    ));
    if let Ok(params) = settings::param_defaults(&get) {
        out.push(("index.mapping.ignore_above", s(&params.ignore_above.to_string())));
        out.push(("index.mapping.ignore_malformed", boolean(params.ignore_malformed)));
        out.push(("index.mapping.exclude_source_vectors", boolean(params.exclude_source_vectors)));
    }
    if let Ok(strings) = settings::dynamic_strings(&get) {
        out.push(("index.mapping.dynamic_strings.auto_text", boolean(strings.auto_text)));
        out.push(("index.mapping.dynamic_strings.auto_keyword_subfield", boolean(strings.auto_keyword_subfield)));
    }
    if let Ok(limits) = settings::field_limits(&get) {
        out.push(("index.mapping.total_fields.ignore_dynamic_beyond_limit", boolean(limits.ignore_dynamic_beyond_limit)));
    }
    if let Ok(source) = settings::source_config(&get) {
        out.push(("index.mapping.source.mode", s(source.mode.name())));
        out.push(("index.mapping.synthetic_source_keep", s(source.keep.as_str())));
        out.push(("index.recovery.use_synthetic_source", boolean(source.synthetic_recovery)));
    }
    out.push(("index.mapping.index_disabled_by_default", boolean(mode.is_strict_columnar())));
    // MAPPING_ID_MODE_DEFAULT precedes the versions this node creates
    out.push(("index.mapping.use_columnar_id_mode_by_default", boolean(mode.is_strict_columnar())));
    if let Ok(skipper) = settings::doc_values_skipper(&get) {
        out.push(("index.mapping.use_doc_values_skipper", boolean(skipper)));
    }
    if let Ok(id) = settings::synthetic_id(&get) {
        out.push(("index.mapping.synthetic_id", boolean(id.is_some())));
    }
    if let Ok(disabled) = settings::sequence_numbers_disabled(&get) {
        out.push(("index.disable_sequence_numbers", boolean(disabled)));
    }
    if let Ok(doc_values_only) = settings::seq_no_doc_values_only(&get) {
        out.push(("index.seq_no.index_options", s(if doc_values_only { "DOC_VALUES_ONLY" } else { "POINTS_AND_DOC_VALUES" })));
    }
    if let Ok(legacy) = settings::es812_postings(&get) {
        out.push(("index.use_legacy_postings_format", boolean(legacy)));
    }
    out.push(("index.use_time_series_doc_values_format", boolean(mode.is_columnar())));
    out.push(("index.use_time_series_doc_values_format_large_block_size", boolean(mode == IndexMode::TimeSeries)));
    // es95CodecEnabledByDefault: a time_series index of this version
    out.push(("index.time_series.es95_codec.enabled", boolean(mode == IndexMode::TimeSeries)));

    // IndexSortConfigDefaults: the mode's sort, or per field given
    let sort = view.sort_default();
    let fields_given = view.list("index.sort.field");
    match &fields_given {
        None => {
            out.push(("index.sort.field", list(sort[0])));
            out.push(("index.sort.order", list(sort[1])));
            out.push(("index.sort.mode", list(sort[2])));
            out.push(("index.sort.missing", list(sort[3])));
        }
        Some(fields) => {
            let orders = view.list("index.sort.order");
            let per_field = |v: &str| SettingValue::List(vec![v.to_string(); fields.len()]);
            out.push(("index.sort.order", per_field("asc")));
            let modes = (0..fields.len())
                .map(|i| match orders.as_ref().and_then(|o| o.get(i)) {
                    Some(o) if o == "desc" => "max".to_string(),
                    _ => "min".to_string(),
                })
                .collect();
            out.push(("index.sort.mode", SettingValue::List(modes)));
            out.push(("index.sort.missing", per_field("_last")));
        }
    }
    out
}

/// IndexScopedSettings.diff(settings, Settings.EMPTY), filtered: the
/// registered settings an index does not hold, with the defaults they
/// take over its settings, by key. `processors`: the processors the node
/// sees (MergeSchedulerConfig's thread count default).
pub fn index_defaults(settings: &BTreeMap<String, SettingValue>, processors: usize) -> BTreeMap<String, SettingValue> {
    registered(settings, processors)
        .into_iter()
        .filter(|(key, _)| !settings.contains_key(*key))
        .map(|(key, value)| (key.to_string(), value))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(pairs: &[(&str, &str)]) -> BTreeMap<String, SettingValue> {
        let mut m: BTreeMap<String, SettingValue> = pairs.iter().map(|(k, v)| (k.to_string(), SettingValue::Str(v.to_string()))).collect();
        m.insert("index.version.created".into(), SettingValue::Str(es_codec::index_metadata::INDEX_VERSION_CURRENT.to_string()));
        m
    }

    fn text(d: &BTreeMap<String, SettingValue>, key: &str) -> String {
        match &d[key] {
            SettingValue::Str(s) => s.clone(),
            SettingValue::List(l) => format!("{l:?}"),
        }
    }

    #[test]
    fn defaults_follow_the_index_settings() {
        let d = index_defaults(&index(&[("index.number_of_shards", "3"), ("index.max_result_window", "50")]), 8);
        assert!(!d.contains_key("index.number_of_shards"));
        assert_eq!(text(&d, "index.number_of_routing_shards"), "3");
        assert_eq!(text(&d, "index.max_rescore_window"), "50");
        assert_eq!(text(&d, "index.refresh_interval"), "1s");
        assert_eq!(text(&d, "index.merge.scheduler.max_thread_count"), "4");
        assert_eq!(text(&d, "index.merge.scheduler.max_merge_count"), "9");
        assert_eq!(text(&d, "index.sort.field"), "[]");
        assert_eq!(text(&d, "index.mapping.source.mode"), "STORED");
        assert_eq!(text(&d, "index.query.default_field"), r#"["*"]"#);
    }

    #[test]
    fn the_index_mode_changes_its_defaults() {
        let tsdb = index_defaults(&index(&[("index.mode", "time_series")]), 2);
        assert_eq!(text(&tsdb, "index.sort.field"), r#"["_tsid", "@timestamp"]"#);
        assert_eq!(text(&tsdb, "index.sort.order"), r#"["asc", "desc"]"#);
        assert_eq!(text(&tsdb, "index.mapping.synthetic_id"), "true");
        assert_eq!(text(&tsdb, "index.seq_no.index_options"), "DOC_VALUES_ONLY");
        let logsdb = index_defaults(&index(&[("index.mode", "logsdb")]), 2);
        assert_eq!(text(&logsdb, "index.mapping.total_fields.ignore_dynamic_beyond_limit"), "true");
        assert_eq!(text(&logsdb, "index.mapping.ignore_above"), "8191");
        assert_eq!(text(&logsdb, "index.codec"), "best_compression");
        assert_eq!(text(&logsdb, "index.sort.mode"), r#"["max"]"#);
        let sorted = index_defaults(&index(&[("index.sort.field", "a,b"), ("index.sort.order", "asc,desc")]), 2);
        assert_eq!(text(&sorted, "index.sort.mode"), r#"["min", "max"]"#);
        assert_eq!(text(&sorted, "index.sort.missing"), r#"["_last", "_last"]"#);
    }
}
