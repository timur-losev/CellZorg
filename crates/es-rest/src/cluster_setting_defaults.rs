// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/common/settings/ClusterSettings.java (BUILT_IN_CLUSTER_SETTINGS)
//   server/src/main/java/org/elasticsearch/common/settings/IndexScopedSettings.java (the node-scoped index settings)
//   server/src/main/java/org/elasticsearch/common/settings/SettingsModule.java (registerSetting: every NodeScope setting)
//   server/src/main/java/org/elasticsearch/common/settings/AbstractScopedSettings.java (diff)
//   server/src/main/java/org/elasticsearch/common/settings/Setting.java (diff, getRaw, existsOrFallbackExists,
//     ListSetting.diff, GroupSetting.diff, AffixSetting.diff, the factories' default renderings)
//   server/src/main/java/org/elasticsearch/common/settings/SecureSetting.java (diff: nothing)
//   server/src/main/java/org/elasticsearch/common/settings/Settings.java (getAsList: a comma-delimited string)
//   server/src/main/java/org/elasticsearch/rest/action/admin/cluster/RestClusterGetSettingsAction.java (response:
//     clusterSettings.diff(the metadata's settings, the node's settings))
//   server/src/main/java/org/elasticsearch/node/NodeConstruction.java (validateSettings: the plugins' settings,
//     the thread pools' builders' settings, addBwcSearchWorkerSettings)
//   server/src/main/java/org/elasticsearch/threadpool/FixedExecutorBuilder.java, ScalingExecutorBuilder.java
//     (the size, queue_size, core, max and keep_alive settings)
//   the declarations of each setting named in the table, under server/src/main/java/org/elasticsearch/
//     (the class is named above each group)
//   modules/data-streams/src/main/java/org/elasticsearch/datastreams/DataStreamsPlugin.java (getSettings),
//     TimeSeriesIndexSettingsProvider.java, lifecycle/DataStreamLifecycleService.java,
//     action/TransportPastTimeSeriesIndexCreationAction.java
//   modules/dot-prefix-validation/src/main/java/org/elasticsearch/validation/DotPrefixValidator.java
//   modules/lang-mustache/src/main/java/org/elasticsearch/script/mustache/MustacheScriptEngine.java
//   modules/lang-painless/src/main/java/org/elasticsearch/painless/CompilerSettings.java
//   modules/reindex/src/main/java/org/elasticsearch/reindex/TransportReindexAction.java, ReindexSettings.java,
//     ReindexSslConfig.java (filtered settings: left out)
//   modules/runtime-fields-common/src/main/java/org/elasticsearch/runtimefields/RuntimeFieldsCommonPlugin.java
//   modules/user-agent/src/main/java/org/elasticsearch/useragent/UserAgentPlugin.java
//   modules/transport-netty4/src/main/java/org/elasticsearch/transport/netty4/Netty4Plugin.java (getSettings)
//
// The node settings this node registers and their defaults, for the
// `defaults` of `GET /_cluster/settings?include_defaults=true`:
// ClusterSettings.diff(the cluster's settings, the node's settings). Each
// registered key setting the cluster's settings do not hold is listed: with
// the node's value when the node's settings hold it or the setting it
// falls back to, else with its default over the cluster's settings (a list
// setting's default always reads the cluster's settings, so a list that
// falls back to another lists that one's default, not the node's value).
// Group, prefix and affix settings list the node's settings they match.
// The registry is the server's built-in settings, the node-scoped index
// settings, the thread pools' settings and those of the modules this node
// lists; settings that x-pack plugins and modules this node does not list
// register are not (DIVERGENCES D-0036).

use es_codec::index_metadata::SettingValue;

use crate::settings_xcontent::Settings;

/// A registered setting's default (Setting.defaultValue).
#[derive(Clone, Copy, Debug)]
enum Def {
    /// one value
    T(&'static str),
    /// a list setting's values
    L(&'static [&'static str]),
    /// the raw value of the setting it falls back to
    F(&'static str),
    /// a list setting that falls back to another list setting
    LF(&'static str),
    /// a value the declaration computes
    C(Computed),
}

use Def::{C, F, L, LF, T};

/// The defaults the declarations compute.
#[derive(Clone, Copy, Debug)]
enum Computed {
    /// ClusterRebalanceAllocationDecider: `always` under the desired
    /// balance allocator, else `indices_all_active`
    AllowRebalance,
    /// RecoverySettings: twice indices.recovery.internal_action_timeout,
    /// in milliseconds
    RecoveryLongTimeout,
    /// DiskThresholdSettings: -1 when the watermark is set, else the
    /// default headroom
    LowHeadroom,
    HighHeadroom,
    FloodStageHeadroom,
    FrozenFloodStageHeadroom,
    /// ThreadPoolMergeExecutorService: -1 when the merge watermark is set,
    /// else the flood stage headroom
    MergeHeadroom,
    /// HierarchyCircuitBreakerService: 95% with the real memory breaker,
    /// else 70%
    BreakerTotalLimit,
    /// NetworkUtils.defaultReuseAddress: off on Windows
    ReuseAddress,
    /// NodeRoleSettings: the roles enabled by default
    NodeRoles,
    /// EsExecutors.NODE_PROCESSORS_SETTING: Double.toString of the JVM's
    /// processors
    NodeProcessors,
    /// IndexingPressure.MAX_REPLICA_BYTES: one and a half times the
    /// primary limit, in bytes
    ReplicaLimit,
    /// IndicesClusterStateService.CONCURRENT_SHARD_CLOSE_LIMIT: the
    /// processors, at most 10
    ConcurrentClosingShards,
    /// Netty4Plugin.WORKER_COUNT: the allocated processors
    NettyWorkerCount,
    /// Netty4Plugin.SETTING_HTTP_NETTY_MAX_COMPOSITE_BUFFER_COMPONENTS:
    /// http.max_content_length over an MTU of 1500 bytes (the default of
    /// the es.net.mtu system property), at least 2
    NettyMaxCompositeBufferComponents,
}

/// The node-level figures the computed defaults read.
#[derive(Clone, Copy, Debug)]
pub struct NodeFigures {
    /// Runtime.availableProcessors (EsExecutors.MAX_NUM_PROCESSORS)
    pub available_processors: i32,
    /// EsExecutors.allocatedProcessors of the node's settings
    pub allocated_processors: i32,
    /// the heap the memory settings' ratios are of
    pub heap: i64,
}

/// ClusterSettings.BUILT_IN_CLUSTER_SETTINGS: each key setting with its
/// default, grouped by the class that declares it.
const BUILT_IN_SETTINGS: &[(&str, Def)] = &[
    // AggregatorFactories
    ("search.aggs.max_nested_depth", T("100")),
    // AllocationBalancingRoundSummaryService
    ("cluster.routing.allocation.desired_balance.balancer_round_summaries_interval", T("10s")),
    ("cluster.routing.allocation.desired_balance.enable_balancer_round_summaries", T("false")),
    ("cluster.routing.allocation.desired_balance.enable_balancer_round_summaries_logging", T("false")),
    // AllocationService
    ("cluster.routing.allocation.preserve_decision_labels", T("false")),
    // AutoCreateIndex
    ("action.auto_create_index", T("true")),
    // AwarenessAllocationDecider
    ("cluster.routing.allocation.awareness.attributes", L(&[])),
    // BalancedShardsAllocator
    ("cluster.routing.allocation.balance.disk_usage", T("2.0E-11")),
    ("cluster.routing.allocation.balance.index", T("0.55")),
    ("cluster.routing.allocation.balance.invalid_weights_log_min_interval", T("5m")),
    ("cluster.routing.allocation.balance.shard", T("0.45")),
    ("cluster.routing.allocation.balance.threshold", T("1.0")),
    ("cluster.routing.allocation.balance.write_load", T("10.0")),
    // BaseRestHandler
    ("rest.action.multi.allow_explicit_index", T("true")),
    // BatchIndexingEnabled
    ("indices.batch_indexing", T("false")),
    // BlobStoreRepository
    ("repositories.blobstore.max_heap_size_for_snapshot_deletion", T("25%")),
    // BoostProfileEnabled
    ("search.boost_profile.enabled", T("false")),
    // BootstrapSettings
    ("bootstrap.ctrlhandler", T("true")),
    ("bootstrap.memory_lock", T("false")),
    ("security.manager.filter_bad_defaults", T("true")),
    // ClusterApplierService
    ("cluster.service.applier.thread.watchdog.interval", T("5m")),
    ("cluster.service.applier.thread.watchdog.quiet_time", T("1h")),
    ("cluster.service.slow_task_logging_threshold", T("30s")),
    ("cluster.service.slow_task_thread_dump_timeout", T("30s")),
    // ClusterBootstrapService
    ("cluster.initial_master_nodes", L(&[])),
    ("discovery.unconfigured_bootstrap_timeout", T("3s")),
    // ClusterFormationFailureHelper
    ("discovery.cluster_formation_warning_timeout", T("10000ms")),
    // ClusterModule
    ("cluster.routing.allocation.type", T("desired_balance")),
    // ClusterName
    ("cluster.name", T("elasticsearch")),
    // ClusterRebalanceAllocationDecider
    ("cluster.routing.allocation.allow_rebalance", C(Computed::AllowRebalance)),
    // ConcurrentRebalanceAllocationDecider
    ("cluster.routing.allocation.cluster_concurrent_frozen_rebalance", F("cluster.routing.allocation.cluster_concurrent_rebalance")),
    ("cluster.routing.allocation.cluster_concurrent_rebalance", T("2")),
    // CoordinationDiagnosticsService
    ("health.master_history.has_master_lookup_timeframe", T("30s")),
    ("health.master_history.identity_changes_threshold", T("4")),
    ("health.master_history.no_master_transitions_threshold", T("4")),
    // Coordinator
    ("cluster.discovery_configuration_check.interval", T("30000ms")),
    ("cluster.publish.info_timeout", T("10000ms")),
    ("cluster.publish.timeout", T("30000ms")),
    // DataStreamAutoShardingService
    ("cluster.auto_sharding.max_write_threads", T("32")),
    ("cluster.auto_sharding.min_write_threads", T("2")),
    ("data_streams.auto_sharding.decrease_shards.cooldown", T("3d")),
    ("data_streams.auto_sharding.excludes", L(&[])),
    ("data_streams.auto_sharding.increase_shards.cooldown", T("270s")),
    // DataStreamFailureStoreSettings
    ("data_streams.failure_store.enabled", L(&[])),
    // DataStreamLifecycle
    ("cluster.lifecycle.default.rollover", T("max_age=auto,max_primary_shard_size=50gb,min_docs=1,max_primary_shard_docs=200000000")),
    // DataStreamLifecycleErrorStore
    ("data_streams.lifecycle.signalling.error_retry_interval", T("10")),
    // DataStreamLifecycleSettings
    ("data_streams.lifecycle.retention.default", T("-1")),
    ("data_streams.lifecycle.retention.failures_default", T("30d")),
    ("data_streams.lifecycle.retention.max", T("-1")),
    // DataTier
    ("cluster.routing.allocation.enforce_default_tier_preference", T("true")),
    // DesiredBalanceComputer
    ("cluster.routing.allocation.desired_balance.max_balance_computation_time_during_index_creation", T("1s")),
    ("cluster.routing.allocation.desired_balance.progress_log_interval", T("1m")),
    // DesiredBalanceReconciler
    ("cluster.routing.allocation.desired_balance.undesired_allocations.log_interval", T("1h")),
    ("cluster.routing.allocation.desired_balance.undesired_allocations.threshold", T("0.1")),
    // DestructiveOperations
    ("action.destructive_requires_name", T("true")),
    // DiscoveryModule
    ("cluster.election.strategy", T("default")),
    ("discovery.seed_providers", L(&[])),
    ("discovery.type", T("multi-node")),
    // DiskThresholdSettings
    ("cluster.routing.allocation.disk.reroute_interval", T("60s")),
    ("cluster.routing.allocation.disk.threshold_enabled", T("true")),
    ("cluster.routing.allocation.disk.watermark.flood_stage", T("95%")),
    ("cluster.routing.allocation.disk.watermark.flood_stage.frozen", T("95%")),
    ("cluster.routing.allocation.disk.watermark.flood_stage.frozen.max_headroom", C(Computed::FrozenFloodStageHeadroom)),
    ("cluster.routing.allocation.disk.watermark.flood_stage.max_headroom", C(Computed::FloodStageHeadroom)),
    ("cluster.routing.allocation.disk.watermark.high", T("90%")),
    ("cluster.routing.allocation.disk.watermark.high.max_headroom", C(Computed::HighHeadroom)),
    ("cluster.routing.allocation.disk.watermark.low", T("85%")),
    ("cluster.routing.allocation.disk.watermark.low.max_headroom", C(Computed::LowHeadroom)),
    // ES95CodecClusterSettingProvider
    ("cluster.time_series.es95_codec.enabled", T("true")),
    // ElectionSchedulerFactory
    ("cluster.election.back_off_time", T("100ms")),
    ("cluster.election.duration", T("500ms")),
    ("cluster.election.initial_timeout", T("100ms")),
    ("cluster.election.max_timeout", T("10s")),
    // EnableAssignmentDecider
    ("cluster.persistent_tasks.allocation.enable", T("all")),
    // Environment
    ("path.data", L(&[])),
    ("path.home", T("")),
    ("path.logs", T("")),
    ("path.repo", L(&[])),
    ("path.shared_data", T("")),
    // EsExecutors
    ("node.processors", C(Computed::NodeProcessors)),
    // FastVectorHighlighter
    ("search.highlight.term_vector_multi_value", T("true")),
    // FollowersChecker
    ("cluster.fault_detection.follower_check.interval", T("1000ms")),
    ("cluster.fault_detection.follower_check.retry_count", T("3")),
    ("cluster.fault_detection.follower_check.timeout", T("10000ms")),
    // FsHealthService
    ("monitor.fs.health.enabled", T("true")),
    ("monitor.fs.health.refresh_interval", T("120s")),
    ("monitor.fs.health.slow_path_logging_threshold", T("5s")),
    // FsRepository
    ("repositories.fs.chunk_size", T("9223372036854775807b")),
    ("repositories.fs.location", F("location")),
    // FsService
    ("monitor.fs.refresh_interval", T("1s")),
    // GatewayService
    ("gateway.expected_data_nodes", T("-1")),
    ("gateway.recover_after_data_nodes", T("-1")),
    ("gateway.recover_after_time", T("0ms")),
    // HandshakingTransportAddressConnector
    ("discovery.probe.connect_timeout", T("30s")),
    ("discovery.probe.handshake_timeout", T("30s")),
    // HealthNodeTaskExecutor
    ("health.node.enabled", T("true")),
    // HealthPeriodicLogger
    ("health.periodic_logger.enabled", T("false")),
    ("health.periodic_logger.output_mode", L(&["logs", "metrics"])),
    ("health.periodic_logger.poll_interval", T("60s")),
    // HierarchyCircuitBreakerService
    ("indices.breaker.fielddata.limit", T("40%")),
    ("indices.breaker.fielddata.overhead", T("1.03")),
    ("indices.breaker.fielddata.type", T("memory")),
    ("indices.breaker.request.limit", T("60%")),
    ("indices.breaker.request.overhead", T("1.0")),
    ("indices.breaker.request.type", T("memory")),
    ("indices.breaker.total.limit", C(Computed::BreakerTotalLimit)),
    ("indices.breaker.total.use_real_memory", T("true")),
    ("network.breaker.inflight_requests.limit", T("100%")),
    ("network.breaker.inflight_requests.overhead", T("2.0")),
    // HttpTransportSettings
    ("http.bind_host", LF("http.host")),
    ("http.client_stats.closed_channels.max_age", T("5m")),
    ("http.client_stats.closed_channels.max_count", T("10000")),
    ("http.client_stats.enabled", T("true")),
    ("http.compression", T("true")),
    ("http.compression_level", T("3")),
    ("http.cors.allow-credentials", T("false")),
    ("http.cors.allow-headers", T("X-Requested-With,Content-Type,Content-Length,Authorization,Accept,User-Agent,X-Elastic-Client-Meta")),
    ("http.cors.allow-methods", T("OPTIONS,HEAD,GET,POST,PUT,DELETE")),
    ("http.cors.allow-origin", T("")),
    ("http.cors.enabled", T("false")),
    ("http.cors.max-age", T("1728000")),
    ("http.detailed_errors.enabled", T("true")),
    ("http.headers.cluster_name.enabled", T("false")),
    ("http.host", L(&[])),
    ("http.max_chunk_size", T("8kb")),
    ("http.max_content_length", T("100mb")),
    ("http.max_header_size", T("16kb")),
    ("http.max_initial_line_length", T("4kb")),
    ("http.max_protobuf_content_length", T("8mb")),
    ("http.max_protobuf_expanded_content_length", T("100mb")),
    ("http.max_warning_header_count", T("-1")),
    ("http.max_warning_header_size", T("-1b")),
    ("http.pipelining.max_events", T("10000")),
    ("http.port", T("9200-9300")),
    ("http.publish_host", LF("http.host")),
    ("http.publish_port", T("-1")),
    ("http.read_timeout", T("0ms")),
    ("http.reset_cookies", T("false")),
    ("http.shutdown_grace_period", T("0ms")),
    ("http.shutdown_poll_period", T("5m")),
    ("http.tcp.keep_alive", F("network.tcp.keep_alive")),
    ("http.tcp.keep_count", F("network.tcp.keep_count")),
    ("http.tcp.keep_idle", F("network.tcp.keep_idle")),
    ("http.tcp.keep_interval", F("network.tcp.keep_interval")),
    ("http.tcp.no_delay", F("network.tcp.no_delay")),
    ("http.tcp.receive_buffer_size", F("network.tcp.receive_buffer_size")),
    ("http.tcp.reuse_address", F("network.tcp.reuse_address")),
    ("http.tcp.send_buffer_size", F("network.tcp.send_buffer_size")),
    ("http.tracer.exclude", L(&[])),
    ("http.tracer.include", L(&[])),
    // HunspellService
    ("indices.analysis.hunspell.dictionary.ignore_case", T("false")),
    ("indices.analysis.hunspell.dictionary.lazy", T("false")),
    // IncrementalBulkService
    ("rest.incremental_bulk", T("true")),
    ("rest.incremental_bulk.request_timeout", T("-1")),
    // IndexBalanceConstraintSettings
    ("cluster.routing.allocation.index_balance_decider.enabled", T("false")),
    ("cluster.routing.allocation.index_balance_decider.excess_shards", T("0")),
    // IndexBalanceMetricsTaskExecutor
    ("cluster.routing.allocation.index_balance_metrics.enabled", T("false")),
    ("cluster.routing.allocation.index_balance_metrics.refresh_interval", T("1m")),
    // IndexGraveyard
    ("cluster.indices.tombstones.size", T("500")),
    // IndexModule
    ("node.store.allow_mmap", T("true")),
    // IndexSettings
    ("indices.query.query_string.allowLeadingWildcard", T("true")),
    ("indices.query.query_string.analyze_wildcard", T("false")),
    ("node._internal.default_refresh_interval", T("1s")),
    // IndexingMemoryController
    ("indices.memory.index_buffer_size", T("10%")),
    ("indices.memory.interval", T("5s")),
    ("indices.memory.max_index_buffer_size", T("-1")),
    ("indices.memory.min_index_buffer_size", T("48mb")),
    ("indices.memory.shard_inactive_time", T("5m")),
    ("indices.pause.on.throttle", T("false")),
    // IndexingPressure
    ("indexing_pressure.memory.coordinating.limit", F("indexing_pressure.memory.limit")),
    ("indexing_pressure.memory.limit", T("10%")),
    ("indexing_pressure.memory.max_operation_size", T("10%")),
    ("indexing_pressure.memory.primary.limit", F("indexing_pressure.memory.limit")),
    ("indexing_pressure.memory.replica.limit", C(Computed::ReplicaLimit)),
    ("indexing_pressure.memory.split_bulk.watermark.high", T("7.5%")),
    ("indexing_pressure.memory.split_bulk.watermark.high.bulk_size", T("1mb")),
    ("indexing_pressure.memory.split_bulk.watermark.low", T("5.0%")),
    ("indexing_pressure.memory.split_bulk.watermark.low.bulk_size", T("4mb")),
    ("indexing_pressure.memory.split_bulk_threshold", T("8.5%")),
    // IndexingStatsSettings
    ("indices.stats.recent_write_load.half_life", T("5m")),
    // IndicesClusterStateService
    ("indices.store.max_concurrent_closing_shards", C(Computed::ConcurrentClosingShards)),
    ("indices.store.shard_lock_retry.interval", T("1s")),
    ("indices.store.shard_lock_retry.timeout", T("1m")),
    // IndicesFieldDataCache
    ("indices.fielddata.cache.expire", T("1h")),
    ("indices.fielddata.cache.size", T("-1b")),
    // IndicesQueryCache
    ("indices.queries.cache.all_segments", T("false")),
    ("indices.queries.cache.count", T("10000")),
    ("indices.queries.cache.size", T("10%")),
    // IndicesRequestCache
    ("indices.requests.cache.expire", T("0ms")),
    ("indices.requests.cache.size", T("1%")),
    // IndicesService
    ("gateway.write_dangling_indices_info", T("true")),
    ("indices.cache.cleanup_interval", T("1m")),
    ("indices.id_field_data.enabled", T("false")),
    // IndicesStore
    ("indices.store.delete.shard.timeout", T("30s")),
    // IngestSettings
    ("ingest.grok.watchdog.interval", T("1s")),
    ("ingest.grok.watchdog.max_execution_time", T("1s")),
    ("ingest.pipeline.max_pipeline_size", T("1mb")),
    ("ingest.pipeline.max_pipelines", T("10000")),
    ("ingest.pipeline.max_total_metadata_size", T("25mb")),
    // InternalClusterInfoService
    ("cluster.info.update.interval", T("30s")),
    ("cluster.info.update.timeout", T("15s")),
    ("cluster.routing.allocation.estimated_heap.threshold_enabled", T("false")),
    // InternalSnapshotsInfoService
    ("cluster.snapshot.info.max_concurrent_fetches", T("5")),
    // JoinValidationService
    ("cluster.join_validation.cache_timeout", T("60s")),
    // JvmGcMonitorService
    ("monitor.jvm.gc.enabled", T("true")),
    ("monitor.jvm.gc.overhead.debug", T("10")),
    ("monitor.jvm.gc.overhead.info", T("25")),
    ("monitor.jvm.gc.overhead.warn", T("50")),
    ("monitor.jvm.gc.refresh_interval", T("1s")),
    // JvmService
    ("monitor.jvm.refresh_interval", T("1s")),
    // LagDetector
    ("cluster.follower_lag.timeout", T("90000ms")),
    // LeaderChecker
    ("cluster.fault_detection.leader_check.interval", T("1000ms")),
    ("cluster.fault_detection.leader_check.retry_count", T("3")),
    ("cluster.fault_detection.leader_check.timeout", T("10000ms")),
    // LocalHealthMonitor
    ("health.reporting.local.monitor.interval", T("30s")),
    // Loggers
    ("logger.level", T("INFO")),
    // MappingUpdatedAction
    ("indices.mapping.dynamic_timeout", T("30s")),
    ("indices.mapping.max_in_flight_updates", T("10")),
    // MasterHistory
    ("master_history.max_age", T("30m")),
    // MasterService
    ("cluster.service.master_service_execution_history_size", T("200")),
    ("cluster.service.master_service_starvation_logging_threshold", T("5m")),
    ("cluster.service.slow_master_task_logging_threshold", T("10s")),
    // MergePolicyConfig
    ("indices.merge.policy.max_merged_segment", T("5gb")),
    ("indices.merge.policy.max_time_based_merged_segment", T("100gb")),
    // Metadata
    ("cluster.blocks.read_only", T("false")),
    ("cluster.blocks.read_only_allow_delete", T("false")),
    // MultiBucketConsumerService
    ("search.max_buckets", T("65536")),
    // NetworkModule
    ("http.type", T("")),
    ("http.type.default", T("")),
    ("transport.type", T("")),
    ("transport.type.default", T("")),
    // NetworkService
    ("network.bind_host", LF("network.host")),
    ("network.host", L(&[])),
    ("network.publish_host", LF("network.host")),
    ("network.server", T("true")),
    ("network.tcp.keep_alive", T("true")),
    ("network.tcp.keep_count", T("-1")),
    ("network.tcp.keep_idle", T("-1")),
    ("network.tcp.keep_interval", T("-1")),
    ("network.tcp.no_delay", T("true")),
    ("network.tcp.receive_buffer_size", T("-1b")),
    ("network.tcp.reuse_address", C(Computed::ReuseAddress)),
    ("network.tcp.send_buffer_size", T("-1b")),
    // NoMasterBlockService
    ("cluster.no_master_block", T("write")),
    // Node
    ("discovery.initial_state_timeout", T("30s")),
    ("indices.breaker.type", T("hierarchy")),
    ("node.external_id", F("node.name")),
    ("node.name", T("")),
    ("node.portsfile", T("false")),
    // NodeConnectionsService
    ("cluster.nodes.reconnect_interval", T("10s")),
    // NodeEnvironment
    ("node.enable_lucene_segment_infos_trace", T("false")),
    ("node.id.seed", T("0")),
    // NodeRoleSettings
    ("node.roles", C(Computed::NodeRoles)),
    // OperationRouting
    ("cluster.routing.use_adaptive_replica_selection", T("true")),
    // OsService
    ("monitor.os.refresh_interval", T("1s")),
    // PageCacheRecycler
    ("cache.recycler.page.limit.heap", T("10%")),
    ("cache.recycler.page.type", T("CONCURRENT")),
    ("cache.recycler.page.weight.bytes", T("1.0")),
    ("cache.recycler.page.weight.ints", T("1.0")),
    ("cache.recycler.page.weight.longs", T("1.0")),
    ("cache.recycler.page.weight.objects", T("0.1")),
    // PeerFinder
    ("discovery.find_peers_interval", T("1000ms")),
    ("discovery.request_peers_timeout", T("3000ms")),
    // PersistedClusterStateService
    ("cluster_state.document_page_size", T("1mb")),
    ("gateway.slow_write_logging_threshold", T("10s")),
    // PersistentTasksClusterService
    ("cluster.persistent_tasks.allocation.recheck_interval", T("30s")),
    // PluginsService
    ("plugin.mandatory", L(&[])),
    // PreResolvedUpdates
    ("indices.pre_resolve_bulk_updates", T("false")),
    // ProcessService
    ("monitor.process.refresh_interval", T("1s")),
    // QueryLogger
    ("elasticsearch.querylog.enabled", T("false")),
    ("elasticsearch.querylog.include.system_indices", T("false")),
    ("elasticsearch.querylog.include.user", T("true")),
    ("elasticsearch.querylog.log_level", T("INFO")),
    ("elasticsearch.querylog.threshold", T("-1")),
    // ReadinessService
    ("readiness.port", T("-1")),
    // Reconfigurator
    ("cluster.auto_shrink_voting_configuration", T("true")),
    // RecoverySettings
    ("indices.recovery.chunk_size", T("512kb")),
    ("indices.recovery.internal_action_long_timeout", C(Computed::RecoveryLongTimeout)),
    ("indices.recovery.internal_action_retry_timeout", T("1m")),
    ("indices.recovery.internal_action_timeout", T("15m")),
    ("indices.recovery.max_bytes_per_sec", T("40mb")),
    ("indices.recovery.max_concurrent_file_chunks", T("2")),
    ("indices.recovery.max_concurrent_operations", T("1")),
    ("indices.recovery.max_concurrent_snapshot_file_downloads", T("5")),
    ("indices.recovery.max_concurrent_snapshot_file_downloads_per_node", T("25")),
    ("indices.recovery.recovery_activity_timeout", F("indices.recovery.internal_action_long_timeout")),
    ("indices.recovery.retry_delay_network", T("5s")),
    ("indices.recovery.retry_delay_state_sync", T("500ms")),
    ("indices.recovery.use_snapshots", T("true")),
    ("node.bandwidth.recovery.disk.read", T("-1")),
    ("node.bandwidth.recovery.disk.write", T("-1")),
    ("node.bandwidth.recovery.factor.read", F("node.bandwidth.recovery.operator.factor.read")),
    ("node.bandwidth.recovery.factor.write", F("node.bandwidth.recovery.operator.factor.write")),
    ("node.bandwidth.recovery.network", T("-1")),
    ("node.bandwidth.recovery.operator.factor", T("0.4")),
    ("node.bandwidth.recovery.operator.factor.max_overcommit", T("100.0")),
    ("node.bandwidth.recovery.operator.factor.read", F("node.bandwidth.recovery.operator.factor")),
    ("node.bandwidth.recovery.operator.factor.write", F("node.bandwidth.recovery.operator.factor")),
    // RemoteClusterPortSettings
    ("remote_cluster.bind_host", LF("remote_cluster.host")),
    ("remote_cluster.host", LF("transport.bind_host")),
    ("remote_cluster.max_request_header_size", T("64kb")),
    ("remote_cluster.port", T("9443")),
    ("remote_cluster.publish_host", LF("remote_cluster.host")),
    ("remote_cluster.publish_port", T("-1")),
    ("remote_cluster.tcp.keep_alive", F("transport.tcp.keep_alive")),
    ("remote_cluster.tcp.keep_count", F("transport.tcp.keep_count")),
    ("remote_cluster.tcp.keep_idle", F("transport.tcp.keep_idle")),
    ("remote_cluster.tcp.keep_interval", F("transport.tcp.keep_interval")),
    ("remote_cluster.tcp.no_delay", F("transport.tcp.no_delay")),
    ("remote_cluster.tcp.reuse_address", F("transport.tcp.reuse_address")),
    ("remote_cluster.tcp.send_buffer_size", F("transport.tcp.send_buffer_size")),
    ("remote_cluster_server.enabled", T("false")),
    // RemoteClusterSettings
    ("cluster.remote.initial_connect_timeout", T("30s")),
    ("cluster.remote.node.attr", T("")),
    // RepositoriesService
    ("repositories.default_repository", T("")),
    // ResourceWatcherService
    ("resource.reload.enabled", T("true")),
    ("resource.reload.interval.high", T("5s")),
    ("resource.reload.interval.low", T("60s")),
    ("resource.reload.interval.medium", F("resource.reload.interval")),
    // RestoreService
    ("snapshot.refresh_repo_uuid_on_restore", T("true")),
    // SameShardAllocationDecider
    ("cluster.routing.allocation.same_shard.host", T("false")),
    // ScriptService
    ("script.allowed_contexts", L(&[])),
    ("script.allowed_types", L(&[])),
    ("script.cache.expire", T("0ms")),
    ("script.cache.max_size", T("3000")),
    ("script.disable_max_compilations_rate", T("false")),
    ("script.max_compilations_rate", T("150/5m")),
    ("script.max_size_in_bytes", T("65535")),
    // SearchModule
    ("indices.query.bool.max_clause_count", T("4096")),
    ("indices.query.bool.max_nested_depth", T("30")),
    ("search.aggs.allowed_inline_metric_scripts", L(&[])),
    ("search.aggs.allowed_stored_metric_scripts", L(&[])),
    ("search.aggs.only_allowed_metric_scripts", T("false")),
    // SearchService
    ("async_search.default_keep_alive", T("5d")),
    ("async_search.max_keep_alive", T("-1")),
    ("search.aggs.rewrite_to_filter_by_filter", T("true")),
    ("search.allow_expensive_queries", T("true")),
    ("search.batched_query_phase", T("true")),
    ("search.ccs.collect_telemetry", T("true")),
    ("search.check_ccs_compatibility", T("false")),
    ("search.default_allow_partial_results", T("true")),
    ("search.default_keep_alive", T("5m")),
    ("search.default_search_timeout", T("-1")),
    ("search.fetch_phase_chunked_enabled", T("true")),
    ("search.fetch_phase_chunked_max_in_flight_chunks", T("3")),
    ("search.fetch_phase_chunked_target_chunk_bytes", T("1mb")),
    ("search.keep_alive_interval", T("1m")),
    ("search.low_level_cancellation", T("true")),
    ("search.max_async_search_response_size", T("10mb")),
    ("search.max_keep_alive", T("24h")),
    ("search.max_open_scroll_context", T("500")),
    ("search.memory_accounting_buffer_size", T("1mb")),
    ("search.online_prewarming_threshold_poolsize_factor", T("10")),
    ("search.pit_relocation_enabled", T("true")),
    ("search.query_phase_parallel_collection_enabled", T("true")),
    ("search.worker_threads_enabled", T("true")),
    // SearchStatsSettings
    ("indices.stats.recent_read_load.half_life", T("5m")),
    // SearchTaskWatchdog
    ("search.task_watchdog.cooldown_period", T("30s")),
    ("search.task_watchdog.coordinator_threshold", T("3s")),
    ("search.task_watchdog.data_node_threshold", T("3s")),
    ("search.task_watchdog.enabled", T("false")),
    ("search.task_watchdog.interval", T("1s")),
    // SeedHostsResolver
    ("discovery.seed_resolver.max_concurrent_resolvers", T("10")),
    ("discovery.seed_resolver.timeout", T("5s")),
    // SettingsBasedSeedHostsProvider
    ("discovery.seed_hosts", L(&[])),
    // ShardLimitValidator
    ("cluster.max_shards_per_node", T("1000")),
    ("cluster.max_shards_per_node.frozen", T("3000")),
    // ShardsAvailabilityHealthIndicatorService
    ("health.shards_availability.primary_unassigned_buffer_time", T("5s")),
    ("health.shards_availability.replica_unassigned_buffer_time", T("25s")),
    // ShardsCapacityHealthIndicatorService
    ("health.shard_capacity.unhealthy_threshold.red", T("5")),
    ("health.shard_capacity.unhealthy_threshold.yellow", T("10")),
    // ShardsLimitAllocationDecider
    ("cluster.routing.allocation.total_shards_per_node", T("-1")),
    // ShutdownPrepareService
    ("node.maximum_reindexing_grace_period", T("10s")),
    ("node.maximum_shutdown_grace_period", T("0ms")),
    // SimulatePipelineTransportAction
    ("ingest_node.transport_action_timeout", T("20s")),
    // SnapshotShutdownProgressTracker
    ("snapshots.shutdown.progress.interval", T("5s")),
    // SnapshotsService
    ("snapshot.max_concurrent_operations", T("1000")),
    ("snapshot.monotonic_end_time", T("true")),
    // Store
    ("indices.store.metrics.enabled", T("false")),
    // SynonymsManagementAPIService
    ("synonyms.max_synonym_rules", T("100000")),
    // SystemIndices
    ("cluster.system_indices.number_of_replicas", F("index.number_of_replicas")),
    // TDigestExecutionHint
    ("search.aggs.tdigest_execution_hint", T("DEFAULT")),
    // ThreadPool
    ("thread_pool.estimated_time_interval", T("200ms")),
    ("thread_pool.estimated_time_interval.warn_threshold", T("5s")),
    ("thread_pool.scheduler.warn_threshold", T("5s")),
    ("thread_pool.write.ewma_alpha", T("0.02")),
    ("thread_pool.write.utilization_ewmr.half_life", F("indices.stats.recent_write_load.half_life")),
    // ThreadPoolMergeExecutorService
    ("indices.merge.disk.check_interval", T("5s")),
    ("indices.merge.disk.watermark.high", F("cluster.routing.allocation.disk.watermark.flood_stage")),
    ("indices.merge.disk.watermark.high.max_headroom", C(Computed::MergeHeadroom)),
    ("indices.merge.thread_pool.max_size_factor", T("1.0")),
    // ThreadPoolMergeScheduler
    ("indices.merge.scheduler.use_thread_pool", T("true")),
    // ThreadWatchdog
    ("network.thread.watchdog.interval", T("5s")),
    ("network.thread.watchdog.quiet_time", T("10m")),
    // ThrottlingAllocationDecider
    ("cluster.routing.allocation.node_concurrent_incoming_recoveries", F("cluster.routing.allocation.node_concurrent_recoveries")),
    ("cluster.routing.allocation.node_concurrent_outgoing_recoveries", F("cluster.routing.allocation.node_concurrent_recoveries")),
    ("cluster.routing.allocation.node_concurrent_recoveries", T("2")),
    ("cluster.routing.allocation.node_initial_primaries_recoveries", T("4")),
    ("cluster.routing.allocation.unthrottle_replica_assignment_in_simulation", T("false")),
    // TransportAddVotingConfigExclusionsAction
    ("cluster.max_voting_config_exclusions", T("10")),
    // TransportBulkAction
    ("data_stream.past_tsdb_index_creation_enabled", T("false")),
    // TransportCloseIndexAction
    ("cluster.indices.close.enable", T("true")),
    // TransportGetAction
    ("stateless.get.realtime.wait_for_active_primary_timeout", T("2m")),
    // TransportGetAllocationStatsAction
    ("cluster.routing.allocation.stats.cache.ttl", T("1m")),
    // TransportHealthNodeAction
    ("health_node.transport_action_timeout", T("5s")),
    // TransportReplicationAction
    ("indices.replication.initial_retry_backoff_bound", T("50ms")),
    ("indices.replication.retry_timeout", T("60s")),
    // TransportSearchAction
    ("action.search.pre_filter_shard_size.default", T("128")),
    ("action.search.shard_count.limit", T("9223372036854775807")),
    // TransportService
    ("transport.enable_stack_protection", T("false")),
    // TransportSettings
    ("transport.bind_host", LF("transport.host")),
    ("transport.connect_timeout", T("30s")),
    ("transport.connections_per_node.bulk", T("3")),
    ("transport.connections_per_node.ping", T("1")),
    ("transport.connections_per_node.recovery", T("2")),
    ("transport.connections_per_node.reg", T("6")),
    ("transport.connections_per_node.state", T("1")),
    ("transport.host", L(&[])),
    ("transport.ping_schedule", T("-1")),
    ("transport.port", T("9300-9399")),
    ("transport.publish_host", LF("transport.host")),
    ("transport.publish_port", T("-1")),
    ("transport.rst_on_close", T("false")),
    ("transport.slow_operation_logging_threshold", T("5s")),
    ("transport.tcp.keep_alive", F("network.tcp.keep_alive")),
    ("transport.tcp.keep_count", F("network.tcp.keep_count")),
    ("transport.tcp.keep_idle", F("network.tcp.keep_idle")),
    ("transport.tcp.keep_interval", F("network.tcp.keep_interval")),
    ("transport.tcp.no_delay", F("network.tcp.no_delay")),
    ("transport.tcp.receive_buffer_size", F("network.tcp.receive_buffer_size")),
    ("transport.tcp.reuse_address", F("network.tcp.reuse_address")),
    ("transport.tcp.send_buffer_size", F("network.tcp.send_buffer_size")),
    ("transport.tracer.exclude", L(&["internal:coordination/fault_detection/*"])),
    ("transport.tracer.include", L(&[])),
    // UndesiredAllocationsTracker
    ("cluster.routing.allocation.desired_balance.undesired_duration_logging.interval", T("5m")),
    ("cluster.routing.allocation.desired_balance.undesired_duration_logging.max_to_track", T("10")),
    ("cluster.routing.allocation.desired_balance.undesired_duration_logging.threshold", T("5m")),
    // WriteLoadConstraintSettings
    ("cluster.routing.allocation.write_load_decider.allocation_utilization_threshold", T("90%")),
    ("cluster.routing.allocation.write_load_decider.hotspot_max_shard_write_load_proportion_threshold", T("95%")),
    ("cluster.routing.allocation.write_load_decider.hotspot_min_shard_write_load_threshold", T("0.001")),
    ("cluster.routing.allocation.write_load_decider.hotspot_utilization_threshold", T("50%")),
    ("cluster.routing.allocation.write_load_decider.log_interval", T("1m")),
    ("cluster.routing.allocation.write_load_decider.queue_latency_threshold", T("3s")),
    ("cluster.routing.allocation.write_load_decider.reroute_interval", T("0ms")),
    ("cluster_info_write_load_forecaster.enabled", T("false")),
    // WriteLoadMetrics
    ("cluster.routing.allocation.write_load_decider.shard_write_load_metrics.enabled", T("true")),
    // SystemIndices.AUTO_EXPAND_REPLICAS_SETTING (AutoExpandReplicas.SYSTEM_INDICES_SETTING)
    ("cluster.system_indices.auto_expand_replicas", F("index.auto_expand_replicas")),
];

/// The modules' node-scoped settings (Plugin.getSettings of the modules
/// this node lists; their index-scoped and filtered ones are left out).
const MODULE_SETTINGS: &[(&str, Def)] = &[
    // DataStreamsPlugin, TimeSeriesIndexSettingsProvider, DataStreamLifecycleService,
    // TransportPastTimeSeriesIndexCreationAction (modules/data-streams)
    ("time_series.poll_interval", T("3m")),
    ("cluster.time_series.support_seq_no_disabled", T("true")),
    ("cluster.time_series.support_synthetic_id", T("true")),
    ("data_streams.lifecycle.poll_interval", T("5m")),
    ("data_streams.lifecycle.target.merge.policy.floor_segment", T("100mb")),
    ("data_streams.lifecycle.target.merge.policy.merge_factor", T("16")),
    ("data_streams.lifecycle.downsampling.max_indices_in_progress", T("10")),
    ("data_streams.past_tsdb_index_interval", T("1d")),
    ("data_streams.lifecycle.target.merge.policy.time_series_merge_factor", T("8")),
    ("data_streams.lifecycle.target.merge.policy.time_series_floor_segment", T("512mb")),
    // DotPrefixValidator (modules/dot-prefix-validation)
    ("cluster.indices.validate_dot_prefixes", T("true")),
    (
        "cluster.indices.validate_ignored_dot_patterns",
        L(&[
            "\\.ml-anomalies-.*",
            "\\.ml-annotations-\\d+",
            "\\.ml-notifications-.*",
            "\\.ml-state.*",
            "\\.ml-stats-.*",
            "\\.slo-observability\\.sli-v\\d+.*",
            "\\.slo-observability\\.summary-v\\d+.*",
            "\\.evaluation-.*",
            "\\.entities\\.v\\d+\\..*",
            "\\.ai-index-.*",
            "\\.monitoring-es-8-.*",
            "\\.monitoring-logstash-8-.*",
            "\\.monitoring-kibana-8-.*",
            "\\.monitoring-beats-8-.*",
            "\\.monitoring-ent-search-8-.*",
            "\\.fleet-fileds-fromhost-data-.*",
            "\\.fleet-fileds-fromhost-meta-.*",
            "\\.fleet-fileds-tohost-data-.*",
            "\\.fleet-fileds-tohost-meta-.*",
            "\\.kibana-reporting.*",
            "\\.slm-history-7.*",
            "\\.search-acl-filter-.*",
        ]),
    ),
    // MustacheScriptEngine (modules/lang-mustache)
    ("mustache.max_output_size_bytes", T("1mb")),
    // CompilerSettings (modules/lang-painless)
    ("script.painless.regex.enabled", T("limited")),
    ("script.painless.regex.limit-factor", T("6")),
    // TransportReindexAction, ReindexSettings (modules/reindex)
    ("reindex.remote.whitelist", L(&[])),
    ("reindex.remote.blocklist", L(&[])),
    ("cluster.reindex.pit.keep_alive", T("15m")),
    ("cluster.reindex.memory_accounting_threshold", T("1mb")),
    // RuntimeFieldsCommonPlugin (modules/runtime-fields-common)
    ("runtime_fields.grok.watchdog.interval", T("1s")),
    ("runtime_fields.grok.watchdog.max_execution_time", T("1s")),
    // UserAgentPlugin (modules/user-agent)
    ("ingest.user_agent.cache_size", T("1000")),
    ("user_agent.cache_size", F("ingest.user_agent.cache_size")),
    // Netty4Plugin (modules/transport-netty4)
    ("http.netty.max_composite_buffer_components", C(Computed::NettyMaxCompositeBufferComponents)),
    ("http.netty.worker_count", T("0")),
    ("http.netty.receive_predictor_size", T("64kb")),
    ("http.netty.tls_handshakes.max_in_progress", T("200")),
    ("http.netty.tls_handshakes.max_delayed", T("1800")),
    ("transport.netty.worker_count", C(Computed::NettyWorkerCount)),
    ("transport.netty.receive_predictor_size", T("64kb")),
    ("transport.netty.receive_predictor_min", F("transport.netty.receive_predictor_size")),
    ("transport.netty.receive_predictor_max", F("transport.netty.receive_predictor_size")),
    ("transport.netty.boss_count", T("1")),
];

/// The index settings that are node-scoped too (IndexScopedSettings
/// .BUILT_IN_INDEX_SETTINGS with Property.NodeScope).
const NODE_SCOPED_INDEX_SETTINGS: &[(&str, Def)] = &[
    // IndexModule
    ("index.store.type", T("")),
    ("index.store.preload", L(&[])),
    ("index.recovery.type", T("")),
    // FsDirectoryFactory
    ("index.store.fs.fs_lock", T("native")),
    ("index.store.fs.directio_async_prefetch_limit", T("64")),
    // EngineConfig.INDEX_CODEC_SETTING: the codec of the standard index
    // mode (index.mode is no node setting)
    ("index.codec", T("default")),
];

/// NodeConstruction.addBwcSearchWorkerSettings
const BWC_SEARCH_WORKER_SETTINGS: &[(&str, Def)] = &[
    ("thread_pool.search_worker.queue_size", T("0")),
    ("thread_pool.search_worker.size", T("0")),
    ("thread_pool.search_throttled.queue_size", T("0")),
    ("thread_pool.search_throttled.size", T("0")),
];

/// Settings a registered one falls back to that are not node settings
/// themselves, with their defaults.
const UNREGISTERED_FALLBACKS: &[(&str, Def)] = &[
    // FsRepository.LOCATION_SETTING
    ("location", T("")),
    // ResourceWatcherService: Frequency.MEDIUM's interval
    ("resource.reload.interval", T("30s")),
    // IndexMetadata.INDEX_NUMBER_OF_REPLICAS_SETTING
    ("index.number_of_replicas", T("1")),
    // AutoExpandReplicas.SETTING
    ("index.auto_expand_replicas", T("false")),
];

/// The group and prefix settings (Setting.groupSetting,
/// Setting.prefixKeySetting): the node's settings under the prefix, as
/// lists for the list settings.
const PREFIXES: &[(&str, bool)] = &[
    // AwarenessAllocationDecider.CLUSTER_ROUTING_ALLOCATION_AWARENESS_FORCE_GROUP_SETTING
    ("cluster.routing.allocation.awareness.force.", false),
    // FilterAllocationDecider: string lists
    ("cluster.routing.allocation.include.", true),
    ("cluster.routing.allocation.exclude.", true),
    ("cluster.routing.allocation.require.", true),
    // ClusterService.USER_DEFINED_METADATA
    ("cluster.metadata.", false),
    // TransportSettings.DEFAULT_FEATURES_SETTING
    ("transport.features.", false),
    // HunspellService.HUNSPELL_DICTIONARY_OPTIONS
    ("indices.analysis.hunspell.dictionary.", false),
    // Node.NODE_ATTRIBUTES
    ("node.attr.", false),
    // ThreadContext.DEFAULT_HEADERS_SETTING
    ("request.headers.", false),
    // Loggers.LOG_LEVEL_SETTING
    ("logger.", false),
    // JvmGcMonitorService.GC_SETTING
    ("monitor.jvm.gc.collector.", false),
];

/// The affix settings (Setting.affixKeySetting): prefix, suffix, and
/// whether the concrete setting is a list. The secure ones
/// (cluster.remote.*.credentials) list nothing.
const AFFIXES: &[(&str, &str, bool)] = &[
    // BreakerSettings
    ("breaker.", "limit", false),
    ("breaker.", "overhead", false),
    ("breaker.", "type", false),
    // RemoteClusterSettings
    ("cluster.remote.", "skip_unavailable", false),
    ("cluster.remote.", "transport.ping_schedule", false),
    ("cluster.remote.", "transport.compress", false),
    ("cluster.remote.", "transport.compression_scheme", false),
    ("cluster.remote.", "mode", false),
    ("cluster.remote.", "proxy_address", false),
    ("cluster.remote.", "proxy_socket_connections", false),
    ("cluster.remote.", "server_name", false),
    ("cluster.remote.", "seeds", true),
    ("cluster.remote.", "proxy", false),
    ("cluster.remote.", "node_connections", false),
    // TransportSettings
    ("transport.profiles.", "publish_host", true),
    ("transport.profiles.", "bind_host", true),
    ("transport.profiles.", "port", false),
    ("transport.profiles.", "publish_port", false),
    ("transport.profiles.", "tcp.no_delay", false),
    ("transport.profiles.", "tcp.keep_alive", false),
    ("transport.profiles.", "tcp.keep_idle", false),
    ("transport.profiles.", "tcp.keep_interval", false),
    ("transport.profiles.", "tcp.keep_count", false),
    ("transport.profiles.", "tcp.reuse_address", false),
    ("transport.profiles.", "tcp.send_buffer_size", false),
    ("transport.profiles.", "tcp.receive_buffer_size", false),
    // ScriptService
    ("script.context.", "cache_max_size", false),
    ("script.context.", "cache_expire", false),
    ("script.context.", "max_compilations_rate", false),
    // CompilerSettings.MAX_ALLOCATION_BYTES (modules/lang-painless)
    ("script.painless.max_allocation_bytes.context.", "limit", false),
];

/// The registered key settings and the view the defaults are taken over.
struct Registry {
    figures: NodeFigures,
    /// the thread pools' settings (ExecutorBuilder.getRegisteredSettings)
    pools: Vec<(String, String)>,
}

impl Registry {
    fn new(figures: NodeFigures) -> Registry {
        let mut pools = Vec::new();
        for pool in crate::thread_pool::pools(figures.allocated_processors) {
            let key = |suffix: &str| format!("thread_pool.{}.{suffix}", pool.name);
            match pool.kind {
                crate::thread_pool::PoolType::Fixed => {
                    pools.push((key("size"), pool.max.to_string()));
                    pools.push((key("queue_size"), pool.queue_size.unwrap_or(-1).to_string()));
                }
                crate::thread_pool::PoolType::Scaling => {
                    pools.push((key("core"), pool.min.to_string()));
                    pools.push((key("max"), pool.max.to_string()));
                    let keep_alive = pool.keep_alive.unwrap_or(0);
                    let text = if keep_alive % 60_000 == 0 { format!("{}m", keep_alive / 60_000) } else { format!("{}s", keep_alive / 1000) };
                    pools.push((key("keep_alive"), text));
                }
            }
        }
        Registry { figures, pools }
    }

    fn default_of(&self, key: &str) -> Option<Def> {
        BUILT_IN_SETTINGS
            .iter()
            .chain(MODULE_SETTINGS)
            .chain(NODE_SCOPED_INDEX_SETTINGS)
            .chain(BWC_SEARCH_WORKER_SETTINGS)
            .chain(UNREGISTERED_FALLBACKS)
            .find(|(k, _)| *k == key)
            .map(|(_, d)| *d)
    }

    /// Setting.getRaw over `settings`: its value there, else its default.
    fn raw(&self, key: &str, settings: &Settings) -> SettingValue {
        if let Some(v) = settings.get(key) {
            return v.clone();
        }
        if let Some((_, v)) = self.pools.iter().find(|(k, _)| k == key) {
            return SettingValue::Str(v.clone());
        }
        match self.default_of(key) {
            Some(d) => self.default_value(d, settings),
            None => SettingValue::Str(String::new()),
        }
    }

    fn text(&self, key: &str, settings: &Settings) -> String {
        match self.raw(key, settings) {
            SettingValue::Str(s) => s,
            SettingValue::List(l) => l.join(","),
        }
    }

    fn default_value(&self, d: Def, settings: &Settings) -> SettingValue {
        let s = |v: &str| SettingValue::Str(v.to_string());
        match d {
            T(v) => s(v),
            L(v) => SettingValue::List(v.iter().map(|x| x.to_string()).collect()),
            F(other) => self.raw(other, settings),
            LF(other) => SettingValue::List(self.list(other, settings)),
            C(c) => self.computed(c, settings),
        }
    }

    /// Settings.getAsList of a list setting, else its default over `settings`.
    fn list(&self, key: &str, settings: &Settings) -> Vec<String> {
        match settings.get(key) {
            Some(v) => as_list(v),
            None => match self.default_of(key) {
                Some(d) => as_list(&self.default_value(d, settings)),
                None => Vec::new(),
            },
        }
    }

    fn computed(&self, c: Computed, settings: &Settings) -> SettingValue {
        let s = |v: &str| SettingValue::Str(v.to_string());
        let exists = |key: &str| settings.contains_key(key);
        match c {
            Computed::AllowRebalance => {
                s(if self.text("cluster.routing.allocation.type", settings) == "desired_balance" { "always" } else { "indices_all_active" })
            }
            Computed::RecoveryLongTimeout => {
                let key = "indices.recovery.internal_action_timeout";
                let millis = es_index::settings::parse_time_value(&self.text(key, settings), key).unwrap_or(900_000);
                SettingValue::Str(format!("{}ms", millis.saturating_mul(2)))
            }
            Computed::LowHeadroom => s(if exists("cluster.routing.allocation.disk.watermark.low") { "-1" } else { "200GB" }),
            Computed::HighHeadroom => s(if exists("cluster.routing.allocation.disk.watermark.high") { "-1" } else { "150GB" }),
            Computed::FloodStageHeadroom => {
                s(if exists("cluster.routing.allocation.disk.watermark.flood_stage") { "-1" } else { "100GB" })
            }
            Computed::FrozenFloodStageHeadroom => {
                s(if exists("cluster.routing.allocation.disk.watermark.flood_stage.frozen") { "-1" } else { "20GB" })
            }
            Computed::MergeHeadroom => {
                if exists("indices.merge.disk.watermark.high") {
                    return s("-1");
                }
                // CLUSTER_ROUTING_ALLOCATION_DISK_FLOOD_STAGE_MAX_HEADROOM_SETTING.get(settings).toString()
                let key = "cluster.routing.allocation.disk.watermark.flood_stage.max_headroom";
                match es_index::byte_size::parse_bytes_size_value(&self.text(key, settings), key) {
                    Ok(v) => SettingValue::Str(v.to_java_string()),
                    Err(_) => s("100gb"),
                }
            }
            Computed::BreakerTotalLimit => {
                let real = es_index::settings::parse_bool_setting(&self.text("indices.breaker.total.use_real_memory", settings));
                s(if real.unwrap_or(true) { "95%" } else { "70%" })
            }
            Computed::ReuseAddress => s(if cfg!(windows) { "false" } else { "true" }),
            Computed::NodeRoles => SettingValue::List(crate::local_node::DEFAULT_ROLES.iter().map(|r| r.to_string()).collect()),
            Computed::NodeProcessors => {
                SettingValue::Str(es_data::java_fmt::java_double(f64::from(self.figures.available_processors)))
            }
            Computed::ReplicaLimit => {
                let key = "indexing_pressure.memory.primary.limit";
                let primary =
                    es_index::breaker::parse_memory_size(&self.text(key, settings), key, self.figures.heap).unwrap_or(0);
                // ByteSizeValue.ofBytes(...).getStringRep()
                SettingValue::Str(format!("{}b", (primary as f64 * 1.5) as i64))
            }
            Computed::ConcurrentClosingShards => SettingValue::Str(self.figures.available_processors.min(10).to_string()),
            Computed::NettyWorkerCount => SettingValue::Str(self.figures.allocated_processors.to_string()),
            Computed::NettyMaxCompositeBufferComponents => {
                let key = "http.max_content_length";
                let bytes = es_index::byte_size::parse_bytes_size_value(&self.text(key, settings), key)
                    .map(|v| v.bytes)
                    .unwrap_or(100 << 20);
                // Math.round((double) (maxContentLength / MTU)), clamped
                SettingValue::Str((bytes / 1500).clamp(2, i32::MAX as i64).to_string())
            }
        }
    }

    /// Setting.existsOrFallbackExists
    fn exists_or_fallback_exists(&self, key: &str, settings: &Settings) -> bool {
        settings.contains_key(key) || matches!(self.default_of(key), Some(F(other)) if self.exists_or_fallback_exists(other, settings))
    }

    fn is_list(d: Def) -> bool {
        matches!(d, L(_) | LF(_) | C(Computed::NodeRoles))
    }

    /// Setting.diff of one key setting
    fn diff_key(&self, out: &mut Settings, key: &str, d: Def, source: &Settings, node: &Settings) {
        if source.contains_key(key) {
            return;
        }
        let value = if Self::is_list(d) {
            // ListSetting.diff: the node's list, else the default over the source
            match node.get(key) {
                Some(v) => SettingValue::List(as_list(v)),
                None => SettingValue::List(as_list(&self.default_value(d, source))),
            }
        } else if self.exists_or_fallback_exists(key, node) {
            self.raw(key, node)
        } else {
            self.raw(key, source)
        };
        out.insert(key.to_string(), value);
    }
}

/// Settings.getAsList: a list as it is, a string split at its commas and
/// trimmed.
fn as_list(v: &SettingValue) -> Vec<String> {
    match v {
        SettingValue::List(l) => l.clone(),
        SettingValue::Str(s) => crate::indices_options::split_string_by_comma(s).into_iter().map(|p| p.trim().to_string()).collect(),
    }
}

/// AffixSetting's key: `prefix`, a namespace of word characters and
/// dashes (dot-separated), then `.suffix`.
fn affix_matches(key: &str, prefix: &str, suffix: &str) -> bool {
    let Some(rest) = key.strip_prefix(prefix) else { return false };
    let Some(namespace) = rest.strip_suffix(suffix).and_then(|n| n.strip_suffix('.')) else { return false };
    !namespace.is_empty()
        && namespace.split('.').all(|part| !part.is_empty() && part.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-'))
}

/// ClusterSettings.diff(source, node): the registered settings `source`
/// (the cluster's persistent and transient settings) does not hold, with
/// the values the node's settings give them.
pub fn cluster_defaults(source: &Settings, node: &Settings, figures: NodeFigures) -> Settings {
    let registry = Registry::new(figures);
    let mut out = Settings::new();
    for (key, d) in BUILT_IN_SETTINGS.iter().chain(MODULE_SETTINGS).chain(NODE_SCOPED_INDEX_SETTINGS).chain(BWC_SEARCH_WORKER_SETTINGS) {
        registry.diff_key(&mut out, key, *d, source, node);
    }
    for (key, value) in &registry.pools {
        if !source.contains_key(key) {
            let v = node.get(key).cloned().unwrap_or_else(|| SettingValue::Str(value.clone()));
            out.insert(key.clone(), v);
        }
    }
    // the group, prefix and affix settings: the node's settings they match
    for (key, value) in node {
        if source.contains_key(key) {
            continue;
        }
        if let Some((_, list)) = PREFIXES.iter().find(|(p, _)| key.len() > p.len() && key.starts_with(p)) {
            let v = if *list { SettingValue::List(as_list(value)) } else { value.clone() };
            out.insert(key.clone(), v);
        } else if let Some((_, _, list)) = AFFIXES.iter().find(|(p, s, _)| affix_matches(key, p, s)) {
            let v = if *list { SettingValue::List(as_list(value)) } else { value.clone() };
            out.insert(key.clone(), v);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    fn settings(pairs: &[(&str, &str)]) -> Settings {
        pairs.iter().map(|(k, v)| (k.to_string(), SettingValue::Str(v.to_string()))).collect()
    }

    fn figures() -> NodeFigures {
        NodeFigures { available_processors: 2, allocated_processors: 2, heap: 2 << 30 }
    }

    fn text(d: &Settings, key: &str) -> String {
        match d.get(key) {
            Some(SettingValue::Str(s)) => s.clone(),
            Some(SettingValue::List(l)) => format!("{l:?}"),
            None => "<absent>".into(),
        }
    }

    #[test]
    fn defaults_read_the_node_settings_and_skip_the_cluster_settings() {
        let node = settings(&[
            ("cluster.name", "yaml"),
            ("node.attr.testattr", "test"),
            ("network.tcp.no_delay", "false"),
            ("network.host", "127.0.0.1"),
            ("cluster.routing.allocation.disk.watermark.low", "1b"),
            ("indices.breaker.total.use_real_memory", "false"),
            ("reindex.remote.whitelist", "127.0.0.1:*,[::1]:*"),
        ]);
        let source = settings(&[("search.max_buckets", "100")]);
        let d = cluster_defaults(&source, &node, figures());
        assert_eq!(text(&d, "cluster.name"), "yaml");
        assert_eq!(text(&d, "node.attr.testattr"), "test");
        assert_eq!(text(&d, "search.max_buckets"), "<absent>");
        // a fallback the node sets
        assert_eq!(text(&d, "http.tcp.no_delay"), "false");
        assert_eq!(text(&d, "transport.tcp.no_delay"), "false");
        // a list falls back over the cluster's settings only
        assert_eq!(text(&d, "network.host"), r#"["127.0.0.1"]"#);
        assert_eq!(text(&d, "network.bind_host"), "[]");
        // computed over the cluster's settings, not the node's
        assert_eq!(text(&d, "cluster.routing.allocation.disk.watermark.low.max_headroom"), "200GB");
        assert_eq!(text(&d, "indices.breaker.total.limit"), "95%");
        assert_eq!(text(&d, "reindex.remote.whitelist"), r#"["127.0.0.1:*", "[::1]:*"]"#);
        assert_eq!(text(&d, "indexing_pressure.memory.replica.limit"), "322122546b");
        assert_eq!(text(&d, "indices.recovery.internal_action_long_timeout"), "1800000ms");
        assert_eq!(text(&d, "indices.merge.disk.watermark.high.max_headroom"), "100gb");
        assert_eq!(text(&d, "node.processors"), "2.0");
        assert_eq!(text(&d, "thread_pool.search.size"), "4");
        assert_eq!(text(&d, "thread_pool.search.queue_size"), "4000");
        assert_eq!(text(&d, "thread_pool.generic.keep_alive"), "30s");
        assert_eq!(text(&d, "thread_pool.flush.keep_alive"), "5m");
        assert_eq!(text(&d, "thread_pool.cluster_coordination.queue_size"), "-1");
        assert_eq!(text(&d, "user_agent.cache_size"), "1000");
        assert_eq!(text(&d, "cluster.system_indices.auto_expand_replicas"), "false");
    }

    #[test]
    fn computed_defaults_follow_the_cluster_settings() {
        let source = settings(&[
            ("cluster.routing.allocation.disk.watermark.flood_stage", "97%"),
            ("indices.recovery.internal_action_timeout", "1m"),
            ("cluster.routing.allocation.node_concurrent_recoveries", "5"),
        ]);
        let d = cluster_defaults(&source, &Settings::new(), figures());
        assert_eq!(text(&d, "cluster.routing.allocation.disk.watermark.flood_stage.max_headroom"), "-1");
        assert_eq!(text(&d, "indices.recovery.internal_action_long_timeout"), "120000ms");
        assert_eq!(text(&d, "cluster.routing.allocation.node_concurrent_incoming_recoveries"), "5");
        assert_eq!(text(&d, "indices.merge.disk.watermark.high"), "97%");
    }

    #[test]
    fn affix_keys_need_a_namespace() {
        assert!(affix_matches("cluster.remote.r1.seeds", "cluster.remote.", "seeds"));
        assert!(!affix_matches("cluster.remote.seeds", "cluster.remote.", "seeds"));
        assert!(affix_matches("transport.profiles.client.tcp.no_delay", "transport.profiles.", "tcp.no_delay"));
        let node = settings(&[("cluster.remote.r1.seeds", "a:1,b:2"), ("cluster.remote.r1.credentials", "x")]);
        let d = cluster_defaults(&Settings::new(), &node, figures());
        assert_eq!(text(&d, "cluster.remote.r1.seeds"), r#"["a:1", "b:2"]"#);
        assert_eq!(text(&d, "cluster.remote.r1.credentials"), "<absent>");
    }
}
