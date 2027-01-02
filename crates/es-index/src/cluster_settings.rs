// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/common/settings/SettingsUpdater.java (updateSettings)
//   server/src/main/java/org/elasticsearch/common/settings/AbstractScopedSettings.java
//     (updateSettings, isValidDelete, applyDeletes, ARCHIVED_SETTINGS_PREFIX)
//   server/src/main/java/org/elasticsearch/action/admin/cluster/settings/TransportClusterUpdateSettingsAction.java
//   server/src/main/java/org/elasticsearch/cluster/metadata/Metadata.java
//     (settings(): the persistent settings, the transient ones over them)
//   server/src/main/java/org/elasticsearch/common/settings/Setting.java
//     (intSetting, boolSetting, enumSetting: their parsers and errors)
//   server/src/main/java/org/elasticsearch/synonyms/SynonymsManagementAPIService.java (MAX_SYNONYM_RULES_SETTING)
//   server/src/main/java/org/elasticsearch/action/support/DestructiveOperations.java (REQUIRES_NAME_SETTING)
//   server/src/main/java/org/elasticsearch/cluster/routing/allocation/decider/EnableAllocationDecider.java
//     (CLUSTER_ROUTING_ALLOCATION_ENABLE_SETTING, Allocation)
//   server/src/main/java/org/elasticsearch/indices/ShardLimitValidator.java (SETTING_CLUSTER_MAX_SHARDS_PER_NODE)
//   server/src/main/java/org/elasticsearch/action/admin/cluster/configuration/TransportAddVotingConfigExclusionsAction.java
//     (MAXIMUM_VOTING_CONFIG_EXCLUSIONS_SETTING)
//   server/src/main/java/org/elasticsearch/search/SearchService.java (DEFAULT_KEEPALIVE_SETTING,
//     MAX_KEEPALIVE_SETTING, MAX_OPEN_SCROLL_CONTEXT, validateKeepAlives,
//     DEFAULT_ALLOW_PARTIAL_SEARCH_RESULTS, ALLOW_EXPENSIVE_QUERIES,
//     ENABLE_REWRITE_AGGS_TO_FILTER_BY_FILTER)
//   server/src/main/java/org/elasticsearch/common/settings/AbstractScopedSettings.java (validateUpdate)
//   server/src/main/java/org/elasticsearch/ingest/IngestSettings.java (MAX_PIPELINES,
//     MAX_PIPELINE_SIZE, MAX_TOTAL_METADATA_SIZE)
//   server/src/main/java/org/elasticsearch/repositories/RepositoriesService.java
//     (DEFAULT_REPOSITORY_SETTING)
//   server/src/main/java/org/elasticsearch/common/settings/Setting.java
//     (Updater.getValue: a consumer's validator failure wrapped)
//   modules/reindex/src/main/java/org/elasticsearch/reindex/ReindexSettings.java
//     (REINDEX_PIT_KEEP_ALIVE_SETTING)
//   server/src/main/java/org/elasticsearch/cluster/metadata/DataStreamLifecycleSettings.java
//     (DATA_STREAMS_DEFAULT_RETENTION_SETTING, DATA_STREAMS_MAX_RETENTION_SETTING,
//      FAILURE_STORE_DEFAULT_RETENTION_SETTING, their validators, createDataStreamGlobalRetention)
//   server/src/main/java/org/elasticsearch/search/SearchModule.java
//     (SCRIPTED_METRICS_AGG_ONLY_ALLOWED_SCRIPTS, SCRIPTED_METRICS_AGG_ALLOWED_INLINE_SCRIPTS,
//      SCRIPTED_METRICS_AGG_ALLOWED_STORED_SCRIPTS)
//   server/src/main/java/org/elasticsearch/node/Node.java, cluster/ClusterName.java,
//     env/Environment.java (the static node settings named here)
//   server/src/main/java/org/elasticsearch/common/network/NetworkModule.java (the type settings)
//   modules/transport-netty4/src/main/java/org/elasticsearch/transport/netty4/Netty4Plugin.java
//     (getSettings: the two dynamic TLS handshake limits, the static netty settings)
//
// The cluster-level settings of the metadata: the persistent ones, which
// the global metadata document stores, and the transient ones, which live
// as long as this process. The cluster settings API updates them as
// SettingsUpdater does. The registry here knows the settings this node
// honours (MODELLED) and a few static node settings; any other key answers
// feature_not_supported (DIVERGENCES D-0036), since the default
// distribution's registry holds x-pack settings this repository may not
// read, so no name can be called unknown with certainty. Keys already in
// the persistent settings (an Elasticsearch data path may hold any dynamic
// setting) are carried through and can be removed.

use std::collections::BTreeMap;

use es_codec::index_metadata::SettingValue;

use crate::byte_size::ByteSizeValue;
use crate::errors::EsException;
use crate::lifecycle_template::GlobalRetention;
use crate::rollover::TimeValue;
use crate::settings::{parse_bool_setting, parse_int_setting, parse_time_value, time_value_string, SettingRaw};

/// SynonymsManagementAPIService.MAX_SYNONYM_RULES_SETTING (Dynamic, NodeScope)
pub const MAX_SYNONYM_RULES: &str = "synonyms.max_synonym_rules";
/// its default (MAX_SYNONYM_RULES)
pub const DEFAULT_MAX_SYNONYM_RULES: i64 = 100_000;
/// DestructiveOperations.REQUIRES_NAME_SETTING (Dynamic, NodeScope)
pub const DESTRUCTIVE_REQUIRES_NAME: &str = "action.destructive_requires_name";
/// EnableAllocationDecider.CLUSTER_ROUTING_ALLOCATION_ENABLE_SETTING (Dynamic, NodeScope)
pub const ALLOCATION_ENABLE: &str = "cluster.routing.allocation.enable";
/// ShardLimitValidator.SETTING_CLUSTER_MAX_SHARDS_PER_NODE (Dynamic, NodeScope)
pub const MAX_SHARDS_PER_NODE: &str = "cluster.max_shards_per_node";
/// its default
pub const DEFAULT_MAX_SHARDS_PER_NODE: i64 = 1000;
/// TransportAddVotingConfigExclusionsAction.MAXIMUM_VOTING_CONFIG_EXCLUSIONS_SETTING
/// (int >= 1, Dynamic, NodeScope)
pub const MAX_VOTING_CONFIG_EXCLUSIONS: &str = "cluster.max_voting_config_exclusions";
/// its default
pub const DEFAULT_MAX_VOTING_CONFIG_EXCLUSIONS: i64 = 10;
/// SearchService.DEFAULT_KEEPALIVE_SETTING (positive time, Dynamic, NodeScope)
pub const DEFAULT_KEEPALIVE: &str = "search.default_keep_alive";
/// SearchService.MAX_KEEPALIVE_SETTING (positive time, Dynamic, NodeScope)
pub const MAX_KEEPALIVE: &str = "search.max_keep_alive";
/// SearchService.MAX_OPEN_SCROLL_CONTEXT (int >= 0, Dynamic, NodeScope)
pub const MAX_OPEN_SCROLL_CONTEXT: &str = "search.max_open_scroll_context";
/// its default
pub const DEFAULT_MAX_OPEN_SCROLL_CONTEXT: i64 = 500;
/// MultiBucketConsumerService.MAX_BUCKET_SETTING (int >= 0, Dynamic,
/// NodeScope): the most buckets the final reduce of a search's
/// aggregations may create.
pub const MAX_BUCKETS: &str = "search.max_buckets";
/// its default (MultiBucketConsumerService.DEFAULT_MAX_BUCKETS)
pub const DEFAULT_MAX_BUCKETS: i64 = 65_536;
/// the keep alives' defaults (5m, 24h), as their TimeValues render
const DEFAULT_KEEPALIVE_DEFAULT: &str = "5m";
const MAX_KEEPALIVE_DEFAULT: &str = "24h";

/// SearchService.DEFAULT_ALLOW_PARTIAL_SEARCH_RESULTS (boolean, default
/// true, Dynamic, NodeScope): whether a search whose request does not say
/// returns the shards that succeeded when others fail.
pub const DEFAULT_ALLOW_PARTIAL_SEARCH_RESULTS: &str = "search.default_allow_partial_results";

/// SearchService.ALLOW_EXPENSIVE_QUERIES (boolean, default true, Dynamic,
/// NodeScope): whether the queries that read every document may run
/// (SearchExecutionContext.allowExpensiveQueries).
pub const ALLOW_EXPENSIVE_QUERIES: &str = "search.allow_expensive_queries";

/// SearchService.ENABLE_REWRITE_AGGS_TO_FILTER_BY_FILTER (boolean, default
/// true, Dynamic, NodeScope): whether aggregations may be rewritten into
/// filter-by-filter collection (AggregationContext
/// .enableRewriteToFilterByFilter).
pub const REWRITE_TO_FILTER_BY_FILTER: &str = "search.aggs.rewrite_to_filter_by_filter";

/// RepositoriesService.DEFAULT_REPOSITORY_SETTING (simpleString, Dynamic,
/// NodeScope): the repository snapshot operations default to; empty for
/// none. It is validated as a repository name, and against the registered
/// repositories when it changes; a default repository cannot be deleted
/// or made read-only.
pub const DEFAULT_REPOSITORY: &str = "repositories.default_repository";

/// AutoCreateIndex.AUTO_CREATE_INDEX_SETTING (true, false or index name
/// patterns, default true, Dynamic, NodeScope): whether a write to a
/// missing index may create it (es-index auto_create).
pub const AUTO_CREATE_INDEX: &str = "action.auto_create_index";

/// TransportBulkAction.PAST_TSDB_INDEX_CREATION_ENABLED_SETTING (boolean,
/// false by default, Dynamic, NodeScope): whether a bulk request creates the
/// backing indices a time_series data stream lacks for documents older than
/// its oldest one (TransportPastTimeSeriesIndexCreationAction).
pub const PAST_TSDB_INDEX_CREATION_ENABLED: &str = "data_stream.past_tsdb_index_creation_enabled";

/// TransportPastTimeSeriesIndexCreationAction.PAST_TSDB_INDEX_INTERVAL (time,
/// 1d by default, between 1h and 7d, Dynamic, NodeScope): the time range of
/// a past backing index.
pub const PAST_TSDB_INDEX_INTERVAL: &str = "data_streams.past_tsdb_index_interval";
const PAST_TSDB_INDEX_INTERVAL_DEFAULT_MS: i64 = 86_400_000;

/// ReindexSettings.REINDEX_PIT_KEEP_ALIVE_SETTING (time, at least 1ms,
/// default 15m, Dynamic, NodeScope): the keep alive of the point in time a
/// reindex reads.
pub const REINDEX_PIT_KEEP_ALIVE: &str = "cluster.reindex.pit.keep_alive";
const REINDEX_PIT_KEEP_ALIVE_DEFAULT_MS: i64 = 15 * 60_000;

/// DataStreamFailureStoreSettings.DATA_STREAM_FAILURE_STORED_ENABLED_SETTING
/// (a list of strings, empty by default, Dynamic, NodeScope): the name
/// patterns (Regex.simpleMatch) of the data streams whose failure store is
/// enabled when their options leave it unset.
pub const FAILURE_STORE_ENABLED: &str = "data_streams.failure_store.enabled";

/// DataStreamLifecycleSettings.DATA_STREAMS_DEFAULT_RETENTION_SETTING
/// (time, -1 for none by default, Dynamic, NodeScope): the retention of a
/// data stream lifecycle that gives none.
pub const DATA_STREAMS_DEFAULT_RETENTION: &str = "data_streams.lifecycle.retention.default";
/// DataStreamLifecycleSettings.DATA_STREAMS_MAX_RETENTION_SETTING (time,
/// -1 for none by default, Dynamic, NodeScope): the longest retention any
/// data stream lifecycle keeps data for.
pub const DATA_STREAMS_MAX_RETENTION: &str = "data_streams.lifecycle.retention.max";
/// DataStreamLifecycleSettings.FAILURE_STORE_DEFAULT_RETENTION_SETTING
/// (time, 30d by default, Dynamic, NodeScope): the retention of a failure
/// store lifecycle that gives none.
pub const FAILURES_DEFAULT_RETENTION: &str = "data_streams.lifecycle.retention.failures_default";
/// DataStreamLifecycleSettings.FAILURES_DEFAULT_RETENTION
const FAILURES_DEFAULT_RETENTION_DEFAULT: &str = "30d";
/// DataStreamLifecycleSettings.MIN_RETENTION_VALUE (10s)
const MIN_RETENTION_MILLIS: i64 = 10_000;
/// TimeValue.MINUS_ONE: a retention setting's "none"
const MINUS_ONE: TimeValue = TimeValue { duration: -1, nanos_per_unit: 1_000_000 };

/// SearchModule.SCRIPTED_METRICS_AGG_ONLY_ALLOWED_SCRIPTS (bool, false by
/// default, Dynamic, NodeScope): whether a scripted_metric aggregation may
/// only run the scripts the two lists below allow.
pub const ONLY_ALLOWED_METRIC_SCRIPTS: &str = "search.aggs.only_allowed_metric_scripts";
/// SearchModule.SCRIPTED_METRICS_AGG_ALLOWED_INLINE_SCRIPTS (a list of
/// strings, empty by default, Dynamic, NodeScope): the sources of the
/// inline scripts allowed.
pub const ALLOWED_INLINE_METRIC_SCRIPTS: &str = "search.aggs.allowed_inline_metric_scripts";
/// SearchModule.SCRIPTED_METRICS_AGG_ALLOWED_STORED_SCRIPTS (a list of
/// strings, empty by default, Dynamic, NodeScope): the ids of the stored
/// scripts allowed.
pub const ALLOWED_STORED_METRIC_SCRIPTS: &str = "search.aggs.allowed_stored_metric_scripts";

/// Netty4Plugin.SETTING_HTTP_NETTY_TLS_HANDSHAKES_MAX_IN_PROGRESS and
/// SETTING_HTTP_NETTY_TLS_HANDSHAKES_MAX_DELAYED (int, at least 0,
/// Dynamic, NodeScope): limits of the TLS handshakes of the HTTP server,
/// which serves no TLS without the security plugin, here as on a node
/// without it.
pub const TLS_HANDSHAKES_MAX_IN_PROGRESS: &str = "http.netty.tls_handshakes.max_in_progress";
pub const TLS_HANDSHAKES_MAX_DELAYED: &str = "http.netty.tls_handshakes.max_delayed";

/// The dynamic cluster settings this node honours.
const MODELLED: [&str; 29] = [
    MAX_SYNONYM_RULES,
    MAX_VOTING_CONFIG_EXCLUSIONS,
    DESTRUCTIVE_REQUIRES_NAME,
    ALLOCATION_ENABLE,
    MAX_SHARDS_PER_NODE,
    DEFAULT_KEEPALIVE,
    MAX_KEEPALIVE,
    MAX_OPEN_SCROLL_CONTEXT,
    MAX_BUCKETS,
    DEFAULT_ALLOW_PARTIAL_SEARCH_RESULTS,
    ALLOW_EXPENSIVE_QUERIES,
    REWRITE_TO_FILTER_BY_FILTER,
    crate::ingest::MAX_PIPELINES,
    crate::ingest::MAX_PIPELINE_SIZE,
    crate::ingest::MAX_TOTAL_METADATA_SIZE,
    DEFAULT_REPOSITORY,
    REINDEX_PIT_KEEP_ALIVE,
    FAILURE_STORE_ENABLED,
    DATA_STREAMS_DEFAULT_RETENTION,
    DATA_STREAMS_MAX_RETENTION,
    FAILURES_DEFAULT_RETENTION,
    ONLY_ALLOWED_METRIC_SCRIPTS,
    ALLOWED_INLINE_METRIC_SCRIPTS,
    ALLOWED_STORED_METRIC_SCRIPTS,
    AUTO_CREATE_INDEX,
    PAST_TSDB_INDEX_CREATION_ENABLED,
    PAST_TSDB_INDEX_INTERVAL,
    TLS_HANDSHAKES_MAX_IN_PROGRESS,
    TLS_HANDSHAKES_MAX_DELAYED,
];

/// Static node settings this node knows (Node.NODE_NAME_SETTING,
/// ClusterName.CLUSTER_NAME_SETTING, Environment.PATH_DATA_SETTING,
/// Node.NODE_EXTERNAL_ID_SETTING; node.attr. is a prefix setting;
/// NetworkModule's type settings; Netty4Plugin's static settings).
const STATIC_NODE_SETTINGS: [&str; 16] = [
    "node.name",
    "cluster.name",
    "path.data",
    "node.external_id",
    "transport.type",
    "transport.type.default",
    "http.type",
    "http.type.default",
    "http.netty.max_composite_buffer_components",
    "http.netty.worker_count",
    "http.netty.receive_predictor_size",
    "transport.netty.worker_count",
    "transport.netty.receive_predictor_size",
    "transport.netty.receive_predictor_min",
    "transport.netty.receive_predictor_max",
    "transport.netty.boss_count",
];
const NODE_ATTR_PREFIX: &str = "node.attr.";

/// AbstractScopedSettings.ARCHIVED_SETTINGS_PREFIX
pub(crate) const ARCHIVED_SETTINGS_PREFIX: &str = "archived.";

/// Flat settings keys in sorted (TreeMap) order.
pub type FlatSettings = BTreeMap<String, SettingValue>;

/// EnableAllocationDecider.Allocation
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Allocation {
    All,
    Primaries,
    NewPrimaries,
    None,
}

/// Setting.enumSetting's parser: Enum.valueOf over the upper-cased text.
pub fn parse_allocation(value: &str) -> Result<Allocation, EsException> {
    match value.to_uppercase().as_str() {
        "ALL" => Ok(Allocation::All),
        "PRIMARIES" => Ok(Allocation::Primaries),
        "NEW_PRIMARIES" => Ok(Allocation::NewPrimaries),
        "NONE" => Ok(Allocation::None),
        other => Err(EsException::illegal_argument(format!(
            "No enum constant org.elasticsearch.cluster.routing.allocation.decider.EnableAllocationDecider.Allocation.{other}"
        ))),
    }
}

/// Setting.positiveTimeSetting's parser (timeSetting with a minimum of
/// 0ms, not filtered): the value in milliseconds.
fn parse_positive_time(text: &str, key: &str) -> Result<i64, EsException> {
    let millis = parse_time_value(text, key)?;
    if millis < 0 {
        return Err(EsException::illegal_argument(format!(
            "failed to parse value [{text}] for setting [{key}], must be >= [0ms]"
        )));
    }
    Ok(millis)
}

/// Setting.timeSetting's parser with a minimum of 1ms.
fn parse_reindex_pit_keep_alive(text: &str) -> Result<i64, EsException> {
    let millis = parse_time_value(text, REINDEX_PIT_KEEP_ALIVE)?;
    if millis < 1 {
        return Err(EsException::illegal_argument(format!(
            "failed to parse value [{text}] for setting [{REINDEX_PIT_KEEP_ALIVE}], must be >= [1ms]"
        )));
    }
    Ok(millis)
}

/// Setting.timeSetting's minMaxTimeValueParser for
/// data_streams.past_tsdb_index_interval: the value in milliseconds,
/// between 1h and 7d.
fn parse_past_tsdb_index_interval(text: &str) -> Result<i64, EsException> {
    let millis = parse_time_value(text, PAST_TSDB_INDEX_INTERVAL)?;
    let bound = |op: &str, rep: &str| {
        EsException::illegal_argument(format!("failed to parse value [{text}] for setting [{PAST_TSDB_INDEX_INTERVAL}], must be {op} [{rep}]"))
    };
    if millis < 3_600_000 {
        return Err(bound(">=", "1h"));
    }
    if millis > 7 * 86_400_000 {
        return Err(bound("<=", "7d"));
    }
    Ok(millis)
}

/// Setting.get over a modelled setting's text (Setting.validateWithoutDependencies).
pub(crate) fn validate_value(key: &str, text: &str) -> Result<(), EsException> {
    match key {
        MAX_SYNONYM_RULES | MAX_SHARDS_PER_NODE | MAX_VOTING_CONFIG_EXCLUSIONS => {
            parse_int_setting(text, 1, i32::MAX as i64, key).map(|_| ())
        }
        DESTRUCTIVE_REQUIRES_NAME
        | DEFAULT_ALLOW_PARTIAL_SEARCH_RESULTS
        | ALLOW_EXPENSIVE_QUERIES
        | REWRITE_TO_FILTER_BY_FILTER
        | ONLY_ALLOWED_METRIC_SCRIPTS
        | PAST_TSDB_INDEX_CREATION_ENABLED => {
            parse_bool_setting(text).map(|_| ())
        }
        ALLOCATION_ENABLE => parse_allocation(text).map(|_| ()),
        // the AutoCreate parser's IllegalArgumentException, with the
        // boolean parse failure before it suppressed
        AUTO_CREATE_INDEX => crate::auto_create::AutoCreate::parse(text).map(|_| ()).map_err(|reason| {
            let mut e = EsException::illegal_argument(reason);
            if let Err(boolean) = parse_bool_setting(text) {
                e.suppressed.push(boolean);
            }
            e
        }),
        DEFAULT_KEEPALIVE | MAX_KEEPALIVE => parse_positive_time(text, key).map(|_| ()),
        REINDEX_PIT_KEEP_ALIVE => parse_reindex_pit_keep_alive(text).map(|_| ()),
        PAST_TSDB_INDEX_INTERVAL => parse_past_tsdb_index_interval(text).map(|_| ()),
        MAX_OPEN_SCROLL_CONTEXT | MAX_BUCKETS | TLS_HANDSHAKES_MAX_IN_PROGRESS | TLS_HANDSHAKES_MAX_DELAYED => {
            parse_int_setting(text, 0, i32::MAX as i64, key).map(|_| ())
        }
        crate::ingest::MAX_PIPELINES => parse_int_setting(text, 1, i32::MAX as i64, key).map(|_| ()),
        // Setting.byteSizeSetting: ByteSizeValue.parseBytesSizeValue
        crate::ingest::MAX_PIPELINE_SIZE | crate::ingest::MAX_TOTAL_METADATA_SIZE => {
            crate::translog_settings::bytes_setting(text, key).map(|_| ())
        }
        // the validator's RepositoryException as it is (a 9.6.0 node answers
        // it unwrapped, with its 500)
        DEFAULT_REPOSITORY => crate::repositories_metadata::validate_default_repository_name(text),
        // Setting.stringListSetting: any list of strings
        FAILURE_STORE_ENABLED | ALLOWED_INLINE_METRIC_SCRIPTS | ALLOWED_STORED_METRIC_SCRIPTS => Ok(()),
        // Setting.timeSetting: TimeValue.parseTimeValue, then the
        // validator's validateIsolatedRetentionValue (a set value of at
        // least 10s; -1 is none); the default-against-maximum check runs over
        // the merged settings (validate_update)
        DATA_STREAMS_DEFAULT_RETENTION | DATA_STREAMS_MAX_RETENTION | FAILURES_DEFAULT_RETENTION => {
            let t = TimeValue::parse(text, key)?;
            if t != MINUS_ONE && t.millis() < MIN_RETENTION_MILLIS {
                return Err(EsException::illegal_argument(format!("Setting '{key}' should be greater than 10s")));
            }
            Ok(())
        }
        k if crate::breaker::DYNAMIC_SETTINGS.contains(&k) => crate::breaker::validate_value(key, text),
        _ => unreachable!("not a modelled cluster setting: {key}"),
    }
}

pub fn is_modelled(key: &str) -> bool {
    MODELLED.contains(&key)
        || crate::breaker::DYNAMIC_SETTINGS.contains(&key)
        || crate::remote_cluster_settings::affix(key).is_some()
}

/// A static setting this node knows: updating it is refused as
/// Elasticsearch refuses it.
fn is_known_static(key: &str) -> bool {
    STATIC_NODE_SETTINGS.contains(&key)
        || [
            crate::remote_cluster_settings::INITIAL_CONNECT_TIMEOUT,
            crate::remote_cluster_settings::NODE_ATTRIBUTE,
            crate::remote_cluster_settings::CONNECTIONS_PER_CLUSTER,
        ]
        .contains(&key)
        || crate::breaker::TYPE_SETTINGS.contains(&key)
        || (key.starts_with(NODE_ATTR_PREFIX) && key.len() > NODE_ATTR_PREFIX.len())
}

/// Settings.get: a list reads as java.util.List.toString.
fn text_of(v: &SettingValue) -> String {
    match v {
        SettingValue::Str(s) => s.clone(),
        SettingValue::List(l) => format!("[{}]", l.join(", ")),
    }
}

/// Regex.simpleMatch
fn simple_match(pattern: &str, key: &str) -> bool {
    crate::glob::glob_match(pattern, key)
}

/// The metadata's cluster settings.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClusterSettings {
    pub persistent: FlatSettings,
    pub transient: FlatSettings,
}

impl ClusterSettings {
    /// Metadata.settings(): a transient value wins over a persistent one.
    pub fn get(&self, key: &str) -> Option<String> {
        self.transient.get(key).or_else(|| self.persistent.get(key)).map(text_of)
    }

    /// The effective value of a modelled int setting (its default when the
    /// metadata does not set it; values in the metadata passed validation).
    fn int_value(&self, key: &str, default: i64) -> i64 {
        self.get(key).and_then(|t| parse_int_setting(&t, 1, i32::MAX as i64, key).ok()).unwrap_or(default)
    }

    pub fn max_synonym_rules(&self) -> i64 {
        self.int_value(MAX_SYNONYM_RULES, DEFAULT_MAX_SYNONYM_RULES)
    }

    pub fn max_shards_per_node(&self) -> i64 {
        self.int_value(MAX_SHARDS_PER_NODE, DEFAULT_MAX_SHARDS_PER_NODE)
    }

    pub fn max_voting_config_exclusions(&self) -> i64 {
        self.int_value(MAX_VOTING_CONFIG_EXCLUSIONS, DEFAULT_MAX_VOTING_CONFIG_EXCLUSIONS)
    }

    pub fn allocation_enable(&self) -> Allocation {
        self.get(ALLOCATION_ENABLE).and_then(|t| parse_allocation(&t).ok()).unwrap_or(Allocation::All)
    }

    /// action.auto_create_index as the cluster settings set it, if they do
    pub fn auto_create_index(&self) -> Option<crate::auto_create::AutoCreate> {
        self.get(AUTO_CREATE_INDEX).and_then(|t| crate::auto_create::AutoCreate::parse(&t).ok())
    }

    /// data_stream.past_tsdb_index_creation_enabled
    pub fn past_tsdb_index_creation_enabled(&self) -> bool {
        self.get(PAST_TSDB_INDEX_CREATION_ENABLED).and_then(|t| parse_bool_setting(&t).ok()).unwrap_or(false)
    }

    /// data_streams.past_tsdb_index_interval in milliseconds
    pub fn past_tsdb_index_interval_ms(&self) -> i64 {
        self.get(PAST_TSDB_INDEX_INTERVAL)
            .and_then(|t| parse_past_tsdb_index_interval(&t).ok())
            .unwrap_or(PAST_TSDB_INDEX_INTERVAL_DEFAULT_MS)
    }

    /// action.destructive_requires_name when the metadata sets it (the
    /// node setting applies otherwise: ClusterSettings.applySettings puts
    /// the metadata settings over the node's).
    pub fn destructive_requires_name(&self) -> Option<bool> {
        self.get(DESTRUCTIVE_REQUIRES_NAME).and_then(|t| parse_bool_setting(&t).ok())
    }

    /// search.allow_expensive_queries (SearchService's consumer of it;
    /// default true)
    /// search.default_allow_partial_results (default true)
    pub fn default_allow_partial_search_results(&self) -> bool {
        self.get(DEFAULT_ALLOW_PARTIAL_SEARCH_RESULTS).and_then(|t| parse_bool_setting(&t).ok()).unwrap_or(true)
    }

    pub fn allow_expensive_queries(&self) -> bool {
        self.get(ALLOW_EXPENSIVE_QUERIES).and_then(|t| parse_bool_setting(&t).ok()).unwrap_or(true)
    }

    /// search.aggs.rewrite_to_filter_by_filter (true when unset)
    pub fn rewrite_to_filter_by_filter(&self) -> bool {
        self.get(REWRITE_TO_FILTER_BY_FILTER).and_then(|t| parse_bool_setting(&t).ok()).unwrap_or(true)
    }

    /// The text of a keep alive setting (its default's when unset).
    fn keep_alive_text(&self, key: &str) -> String {
        self.get(key).unwrap_or_else(|| if key == DEFAULT_KEEPALIVE { DEFAULT_KEEPALIVE_DEFAULT } else { MAX_KEEPALIVE_DEFAULT }.to_string())
    }

    /// search.default_keep_alive in milliseconds
    pub fn default_keep_alive_ms(&self) -> i64 {
        parse_positive_time(&self.keep_alive_text(DEFAULT_KEEPALIVE), DEFAULT_KEEPALIVE).unwrap_or(5 * 60_000)
    }

    /// search.max_keep_alive in milliseconds
    pub fn max_keep_alive_ms(&self) -> i64 {
        parse_positive_time(&self.keep_alive_text(MAX_KEEPALIVE), MAX_KEEPALIVE).unwrap_or(24 * 3_600_000)
    }

    /// cluster.reindex.pit.keep_alive in milliseconds
    pub fn reindex_pit_keep_alive_ms(&self) -> i64 {
        self.get(REINDEX_PIT_KEEP_ALIVE)
            .and_then(|t| parse_reindex_pit_keep_alive(&t).ok())
            .unwrap_or(REINDEX_PIT_KEEP_ALIVE_DEFAULT_MS)
    }

    /// repositories.default_repository (empty when unset)
    pub fn default_repository(&self) -> String {
        self.get(DEFAULT_REPOSITORY).unwrap_or_default()
    }

    /// ingest.pipeline.max_pipelines
    pub fn max_pipelines(&self) -> i64 {
        self.int_value(crate::ingest::MAX_PIPELINES, crate::ingest::DEFAULT_MAX_PIPELINES)
    }

    /// A byte size setting's value (its default when unset).
    fn byte_size_value(&self, key: &str, default_mb: i64) -> ByteSizeValue {
        self.get(key)
            .and_then(|t| crate::translog_settings::bytes_setting(&t, key).ok())
            .unwrap_or(ByteSizeValue { bytes: default_mb * 1024 * 1024, desired_unit: crate::byte_size::Unit::Mb })
    }

    /// ingest.pipeline.max_pipeline_size (1mb)
    pub fn max_pipeline_size(&self) -> ByteSizeValue {
        self.byte_size_value(crate::ingest::MAX_PIPELINE_SIZE, 1)
    }

    /// ingest.pipeline.max_total_metadata_size (25mb)
    pub fn max_total_pipeline_metadata_size(&self) -> ByteSizeValue {
        self.byte_size_value(crate::ingest::MAX_TOTAL_METADATA_SIZE, 25)
    }

    /// DataStreamFailureStoreSettings.setEnabledByNamePatterns: the
    /// setting's patterns.
    pub fn failure_store_enabled_patterns(&self) -> Vec<String> {
        self.string_list(FAILURE_STORE_ENABLED)
    }

    /// search.aggs.only_allowed_metric_scripts (false)
    pub fn only_allowed_metric_scripts(&self) -> bool {
        self.get(ONLY_ALLOWED_METRIC_SCRIPTS).and_then(|t| parse_bool_setting(&t).ok()).unwrap_or(false)
    }

    /// search.aggs.allowed_inline_metric_scripts
    pub fn allowed_inline_metric_scripts(&self) -> Vec<String> {
        self.string_list(ALLOWED_INLINE_METRIC_SCRIPTS)
    }

    /// search.aggs.allowed_stored_metric_scripts
    pub fn allowed_stored_metric_scripts(&self) -> Vec<String> {
        self.string_list(ALLOWED_STORED_METRIC_SCRIPTS)
    }

    /// A list setting's value (Settings.getAsList: a string is split at its
    /// commas as String.split does, which drops trailing empty parts, and
    /// the parts are trimmed), empty when unset.
    /// Metadata.settings(): the persistent settings, the transient ones
    /// over them.
    pub fn merged(&self) -> FlatSettings {
        let mut m = self.persistent.clone();
        m.extend(self.transient.iter().map(|(k, v)| (k.clone(), v.clone())));
        m
    }

    fn string_list(&self, key: &str) -> Vec<String> {
        match self.transient.get(key).or_else(|| self.persistent.get(key)) {
            Some(SettingValue::List(l)) => l.clone(),
            Some(SettingValue::Str(s)) => {
                let mut parts: Vec<&str> = s.split(',').collect();
                while parts.last().is_some_and(|p| p.is_empty()) {
                    parts.pop();
                }
                parts.into_iter().map(|p| p.trim().to_string()).collect()
            }
            None => Vec::new(),
        }
    }

    /// search.max_open_scroll_context
    pub fn max_open_scroll_context(&self) -> i64 {
        self.get(MAX_OPEN_SCROLL_CONTEXT)
            .and_then(|t| parse_int_setting(&t, 0, i32::MAX as i64, MAX_OPEN_SCROLL_CONTEXT).ok())
            .unwrap_or(DEFAULT_MAX_OPEN_SCROLL_CONTEXT)
    }

    /// search.max_buckets
    pub fn max_buckets(&self) -> i64 {
        self.get(MAX_BUCKETS)
            .and_then(|t| parse_int_setting(&t, 0, i32::MAX as i64, MAX_BUCKETS).ok())
            .unwrap_or(DEFAULT_MAX_BUCKETS)
    }

    /// A retention setting's value: getSettingValueOrNull, -1 being none.
    fn retention(&self, key: &str) -> Option<TimeValue> {
        let text = self.get(key).or_else(|| (key == FAILURES_DEFAULT_RETENTION).then(|| FAILURES_DEFAULT_RETENTION_DEFAULT.to_string()))?;
        TimeValue::parse(&text, key).ok().filter(|t| *t != MINUS_ONE)
    }

    /// DataStreamLifecycleSettings.getGlobalRetention(failureStore): none
    /// when neither the default (the failures default for the failure
    /// store) nor the maximum retention is set; a default greater than the
    /// maximum is left out.
    pub fn global_retention(&self, failure_store: bool) -> Option<GlobalRetention> {
        let default = self.retention(if failure_store { FAILURES_DEFAULT_RETENTION } else { DATA_STREAMS_DEFAULT_RETENTION });
        let max = self.retention(DATA_STREAMS_MAX_RETENTION);
        if default.is_none() && max.is_none() {
            return None;
        }
        if let (Some(d), Some(m)) = (default, max) {
            if d.millis() > m.millis() {
                return Some(GlobalRetention { default_retention: None, max_retention: max });
            }
        }
        Some(GlobalRetention { default_retention: default, max_retention: max })
    }

    /// validateGlobalRetentionConfiguration over the merged settings: the
    /// default not greater than the maximum. The default's and the
    /// maximum's updaters both run it, so the failure comes twice, the
    /// second suppressed (ExceptionsHelper.rethrowAndSuppress).
    fn validate_retention(&self) -> Result<(), EsException> {
        if let (Some(d), Some(m)) = (self.retention(DATA_STREAMS_DEFAULT_RETENTION), self.retention(DATA_STREAMS_MAX_RETENTION)) {
            if d.millis() > m.millis() {
                let failure = || {
                    EsException::illegal_argument(format!(
                        "Setting [{DATA_STREAMS_DEFAULT_RETENTION}={}] cannot be greater than [{DATA_STREAMS_MAX_RETENTION}={}].",
                        d.string_rep(),
                        m.string_rep()
                    ))
                };
                return Err(EsException::first_suppressing_others(vec![failure(), failure()]).expect("two failures"));
            }
        }
        Ok(())
    }

    /// AbstractScopedSettings.validateUpdate over the merged settings: the
    /// update consumers' validators, here SearchService.validateKeepAlives
    /// (the values render as their TimeValues do) and the retention
    /// settings' validators.
    pub(crate) fn validate_update(&self) -> Result<(), EsException> {
        self.validate_retention()?;
        crate::remote_cluster_settings::validate_group(&self.merged())?;
        if self.default_keep_alive_ms() > self.max_keep_alive_ms() {
            let render = |key: &str| {
                let text = self.keep_alive_text(key);
                time_value_string(&text, key).unwrap_or(text)
            };
            return Err(EsException::illegal_argument(format!(
                "Default keep alive setting for request [{DEFAULT_KEEPALIVE}] should be smaller than max keep alive \
                 [{MAX_KEEPALIVE}], was ({} > {})",
                render(DEFAULT_KEEPALIVE),
                render(MAX_KEEPALIVE)
            )));
        }
        Ok(())
    }
}

/// The settings an update applied, and whether the metadata changed.
#[derive(Debug, Clone, Default)]
pub struct ClusterSettingsUpdate {
    pub transient_updates: FlatSettings,
    pub persistent_updates: FlatSettings,
    pub changed: bool,
    pub settings: ClusterSettings,
}

fn to_value(raw: &SettingRaw) -> Option<SettingValue> {
    match raw {
        SettingRaw::Str(s) => Some(SettingValue::Str(s.clone())),
        SettingRaw::List(l) => Some(SettingValue::List(l.clone())),
        SettingRaw::Null => None,
    }
}

/// AbstractScopedSettings.isValidDelete(key, onlyDynamic = true) over the
/// target: a modelled (dynamic, not final) setting, an archived one, or a
/// setting the metadata already holds (only dynamic settings get there).
fn is_valid_delete(key: &str, target: &FlatSettings) -> bool {
    is_modelled(key) || key.starts_with(ARCHIVED_SETTINGS_PREFIX) || target.contains_key(key)
}

/// AbstractScopedSettings.updateSettings(toApply, target, updates, type,
/// onlyDynamic = true): whether the target changed.
fn update_scope(
    to_apply: &BTreeMap<String, SettingRaw>,
    target: &mut FlatSettings,
    updates: &mut FlatSettings,
    scope: &str,
) -> Result<bool, EsException> {
    let mut changed = false;
    let mut to_remove = Vec::new();
    let mut builder = FlatSettings::new();
    for (key, raw) in to_apply {
        let is_delete = matches!(raw, SettingRaw::Null);
        if is_delete && (is_valid_delete(key, target) || key.ends_with('*')) {
            // accepted deletes: the wildcard expressions are resolved below
            to_remove.push(key.clone());
        } else if is_known_static(key) {
            return Err(EsException::illegal_argument(format!("{scope} setting [{key}], not dynamically updateable")));
        } else if !is_modelled(key) {
            return Err(EsException::not_supported(format!("the {scope} cluster setting [{key}] is not supported yet")));
        } else {
            let value = to_value(raw).expect("a modelled setting's null is a valid delete");
            if crate::remote_cluster_settings::affix(key).is_some() {
                crate::remote_cluster_settings::validate_value(key, &value)?;
            } else {
                validate_value(key, &text_of(&value))?;
            }
            changed |= target.get(key) != Some(&value);
            builder.insert(key.clone(), value.clone());
            updates.insert(key.clone(), value);
        }
    }
    // applyDeletes: each expression removes the target's keys it matches
    for pattern in &to_remove {
        let keys: Vec<String> = target.keys().filter(|k| simple_match(pattern, k)).cloned().collect();
        for k in keys {
            if is_valid_delete(&k, target) {
                target.remove(&k);
                changed = true;
            }
        }
    }
    target.extend(builder);
    Ok(changed)
}

/// SettingsUpdater.updateSettings: the transient settings, then the
/// persistent ones.
pub fn update(
    current: &ClusterSettings,
    transient_to_apply: &BTreeMap<String, SettingRaw>,
    persistent_to_apply: &BTreeMap<String, SettingRaw>,
) -> Result<ClusterSettingsUpdate, EsException> {
    let mut out = ClusterSettingsUpdate { settings: current.clone(), ..Default::default() };
    out.changed |= update_scope(transient_to_apply, &mut out.settings.transient, &mut out.transient_updates, "transient")?;
    out.changed |= update_scope(persistent_to_apply, &mut out.settings.persistent, &mut out.persistent_updates, "persistent")?;
    // the dry run of the resulting settings (SettingsUpdater.updateSettings)
    out.settings.validate_update()?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn failure_store_enabled_patterns_split_as_get_as_list() {
        let mut c = ClusterSettings::default();
        assert!(c.failure_store_enabled_patterns().is_empty());
        c.persistent.insert(FAILURE_STORE_ENABLED.into(), SettingValue::Str("a-*, ,b,,".into()));
        assert_eq!(c.failure_store_enabled_patterns(), vec!["a-*", "", "b"]);
        c.transient.insert(FAILURE_STORE_ENABLED.into(), SettingValue::List(vec!["x".into()]));
        assert_eq!(c.failure_store_enabled_patterns(), vec!["x"]);
        assert!(is_modelled(FAILURE_STORE_ENABLED));
        assert!(validate_value(FAILURE_STORE_ENABLED, "anything").is_ok());
    }

    use super::*;

    fn raw(pairs: &[(&str, Option<&str>)]) -> BTreeMap<String, SettingRaw> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.map(|s| SettingRaw::Str(s.to_string())).unwrap_or(SettingRaw::Null)))
            .collect()
    }

    #[test]
    fn updates_and_resets_like_the_settings_updater() {
        let none = BTreeMap::new();
        let u = update(&ClusterSettings::default(), &none, &raw(&[(MAX_SYNONYM_RULES, Some("3"))])).unwrap();
        assert!(u.changed);
        assert_eq!(u.settings.max_synonym_rules(), 3);
        assert_eq!(u.persistent_updates.len(), 1);
        // the same value again changes nothing but is still reported
        let again = update(&u.settings, &none, &raw(&[(MAX_SYNONYM_RULES, Some("3"))])).unwrap();
        assert!(!again.changed);
        assert_eq!(again.persistent_updates.len(), 1);
        // a transient value wins
        let t = update(&u.settings, &raw(&[(MAX_SYNONYM_RULES, Some("5"))]), &none).unwrap();
        assert_eq!(t.settings.max_synonym_rules(), 5);
        // a wildcard delete runs before the request's own puts
        let w = update(&t.settings, &none, &raw(&[("synonyms.*", None), (MAX_SHARDS_PER_NODE, Some("7"))])).unwrap();
        assert_eq!(w.settings.persistent.len(), 1);
        assert_eq!(w.settings.max_shards_per_node(), 7);
        assert_eq!(w.settings.max_synonym_rules(), 5);
    }

    #[test]
    fn refuses_like_the_setting_definitions() {
        let none = BTreeMap::new();
        let e = update(&ClusterSettings::default(), &none, &raw(&[(MAX_SYNONYM_RULES, Some("0"))])).unwrap_err();
        assert_eq!(e.reason, "Failed to parse value [0] for setting [synonyms.max_synonym_rules] must be >= 1");
        let e = update(&ClusterSettings::default(), &none, &raw(&[(ALLOCATION_ENABLE, Some("bogus"))])).unwrap_err();
        assert!(e.reason.ends_with("EnableAllocationDecider.Allocation.BOGUS"));
        let e = update(&ClusterSettings::default(), &none, &raw(&[("node.name", Some("x"))])).unwrap_err();
        assert_eq!(e.reason, "persistent setting [node.name], not dynamically updateable");
        let e = update(&ClusterSettings::default(), &raw(&[("foo.bar", None)]), &none).unwrap_err();
        assert_eq!(e.error_type, "feature_not_supported");
        let ok = update(&ClusterSettings::default(), &none, &raw(&[("archived.foo", None)])).unwrap();
        assert!(!ok.changed);
        assert_eq!(parse_allocation("New_Primaries").unwrap(), Allocation::NewPrimaries);
        let e = update(&ClusterSettings::default(), &none, &raw(&[(MAX_BUCKETS, Some("-1"))])).unwrap_err();
        assert_eq!(e.reason, "Failed to parse value [-1] for setting [search.max_buckets] must be >= 0");
        let ok = update(&ClusterSettings::default(), &none, &raw(&[(MAX_BUCKETS, Some("3"))])).unwrap();
        assert_eq!(ok.settings.max_buckets(), 3);
        assert_eq!(ClusterSettings::default().max_buckets(), 65_536);
    }

    #[test]
    fn retention_settings_validate_and_make_the_global_retention() {
        let none = BTreeMap::new();
        let d = ClusterSettings::default();
        assert_eq!(d.global_retention(false), None);
        let failures = d.global_retention(true).unwrap();
        assert_eq!((failures.default_retention.map(|t| t.string_rep()), failures.max_retention), (Some("30d".into()), None));
        let e = update(&d, &none, &raw(&[(DATA_STREAMS_DEFAULT_RETENTION, Some("5s"))])).unwrap_err();
        assert_eq!(e.reason, "Setting 'data_streams.lifecycle.retention.default' should be greater than 10s");
        assert!(e.suppressed.is_empty());
        let e = update(&d, &none, &raw(&[(DATA_STREAMS_DEFAULT_RETENTION, Some("-5s"))])).unwrap_err();
        assert!(e.reason.ends_with("as a time value: negative durations are not supported"));
        let e = update(&d, &none, &raw(&[(DATA_STREAMS_DEFAULT_RETENTION, Some("10d")), (DATA_STREAMS_MAX_RETENTION, Some("5d"))])).unwrap_err();
        assert_eq!(e.reason, "Setting [data_streams.lifecycle.retention.default=10d] cannot be greater than [data_streams.lifecycle.retention.max=5d].");
        assert_eq!(e.suppressed.len(), 1);
        assert!(update(&d, &none, &raw(&[(DATA_STREAMS_DEFAULT_RETENTION, Some("-1"))])).unwrap().settings.global_retention(false).is_none());
        let u = update(&d, &none, &raw(&[(DATA_STREAMS_DEFAULT_RETENTION, Some("7d")), (DATA_STREAMS_MAX_RETENTION, Some("9d"))])).unwrap();
        let g = u.settings.global_retention(false).unwrap();
        assert_eq!((g.default_retention.unwrap().string_rep(), g.max_retention.unwrap().string_rep()), ("7d".into(), "9d".into()));
        // the failures default above the maximum is left out
        let f = u.settings.global_retention(true).unwrap();
        assert_eq!((f.default_retention, f.max_retention.unwrap().string_rep()), (None, "9d".into()));
    }

    #[test]
    fn expensive_queries_may_be_disallowed() {
        let none = BTreeMap::new();
        assert!(ClusterSettings::default().allow_expensive_queries());
        let u = update(&ClusterSettings::default(), &none, &raw(&[(ALLOW_EXPENSIVE_QUERIES, Some("false"))])).unwrap();
        assert!(!u.settings.allow_expensive_queries());
        let reset = update(&u.settings, &none, &raw(&[(ALLOW_EXPENSIVE_QUERIES, None)])).unwrap();
        assert!(reset.settings.allow_expensive_queries());
        let e = update(&ClusterSettings::default(), &none, &raw(&[(ALLOW_EXPENSIVE_QUERIES, Some("nope"))])).unwrap_err();
        assert_eq!(e.reason, "Failed to parse value [nope] as only [true] or [false] are allowed.");
    }

    #[test]
    fn the_default_repository_is_a_repository_name() {
        let none = BTreeMap::new();
        let u = update(&ClusterSettings::default(), &none, &raw(&[(DEFAULT_REPOSITORY, Some("repo"))])).unwrap();
        assert_eq!(u.settings.default_repository(), "repo");
        let cleared = update(&u.settings, &none, &raw(&[(DEFAULT_REPOSITORY, None)])).unwrap();
        assert_eq!(cleared.settings.default_repository(), "");
        let e = update(&ClusterSettings::default(), &none, &raw(&[(DEFAULT_REPOSITORY, Some("a#b"))])).unwrap_err();
        assert_eq!((e.error_type.as_str(), e.reason.as_str()), ("repository_exception", "[a#b] must not contain '#'"));
    }

    #[test]
    fn keep_alives_validate_together() {
        let none = BTreeMap::new();
        let d = ClusterSettings::default();
        assert_eq!((d.default_keep_alive_ms(), d.max_keep_alive_ms()), (300_000, 86_400_000));
        assert_eq!(d.max_open_scroll_context(), 500);
        let u = update(&d, &none, &raw(&[(DEFAULT_KEEPALIVE, Some("1m")), (MAX_KEEPALIVE, Some("1m"))])).unwrap();
        assert_eq!(u.settings.max_keep_alive_ms(), 60_000);
        let e = update(&d, &none, &raw(&[(MAX_KEEPALIVE, Some("90s"))])).unwrap_err();
        assert_eq!(
            e.reason,
            "Default keep alive setting for request [search.default_keep_alive] should be smaller than max keep alive \
             [search.max_keep_alive], was (5m > 1.5m)"
        );
        let e = update(&d, &none, &raw(&[(DEFAULT_KEEPALIVE, Some("-1"))])).unwrap_err();
        assert_eq!(e.reason, "failed to parse value [-1] for setting [search.default_keep_alive], must be >= [0ms]");
        let e = update(&d, &none, &raw(&[(MAX_OPEN_SCROLL_CONTEXT, Some("-1"))])).unwrap_err();
        assert_eq!(e.reason, "Failed to parse value [-1] for setting [search.max_open_scroll_context] must be >= 0");
    }
}
