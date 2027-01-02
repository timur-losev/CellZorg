// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/rest/RestController.java (route dispatch,
//     dispatchBadRequest, the Content-Type check of dispatchRequest)
//   server/src/main/java/org/elasticsearch/http/AbstractHttpServerTransport.java
//     (handleIncomingRequest: bad requests before routing)
//   server/src/main/java/org/elasticsearch/http/DefaultRestChannel.java (sendResponse: the
//     response headers), HttpUtils.java (the date header), RestResponse.java (filterHeaders)
//   server/src/main/java/org/elasticsearch/rest/RestHandler.java (mediaTypesValid), RestBulkAction.mediaTypesValid
//   server/src/main/java/org/elasticsearch/common/cli/EnvironmentAwareCommand.java (createEnv: the -E checks)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The node's REST surface: route dispatch to the document, index and
// search APIs (search.rs). Indices this node manages are writable;
// indices of an existing persisted cluster state it cannot serve, or
// given as name=dir, are read from their latest commit. Unknown
// parameters are rejected, never ignored.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use es_index::blocks::ClusterBlock;
use es_index::errors::EsException;
use es_index::indices::{IndexService, IndicesService};
use es_index::resize::ResizeType;
use es_index::routing::IndexRouting;
use serde_json::Value;

use crate::documents::IndexHandler;
use crate::dsl::{self, DslError};
use crate::http::{Request, Response};
use crate::media_type::XContentType;
use crate::rest::{error_response, no_handler, RestRequest};
use crate::router::{Routed, SpecRoute};

/// A read-only index: its shards served from their latest commits.
pub struct IndexEntry {
    /// the Lucene directory of each shard, by shard number
    pub dirs: Vec<PathBuf>,
    /// flattened mapping kinds; None = infer from field infos
    pub kinds: Option<dsl::FieldMap>,
    /// the mapping has dense_vector fields, whose values the stored source
    /// leaves out
    pub dense_vectors: bool,
    /// its source is synthetic or columnar_stored
    /// (index.mapping.source.mode): no _source is stored as sent
    pub synthetic_source: bool,
    pub number_of_shards: u32,
    pub replicas: u32,
    pub hidden: bool,
    /// how its documents are spread over its shards (search routing);
    /// the reason when that routing is not supported
    pub routing: Result<IndexRouting, String>,
    /// the index UUID ("_na_" when served from a bare directory)
    pub uuid: String,
    /// its cluster blocks (from its state and index.blocks.* settings)
    pub blocks: Vec<&'static ClusterBlock>,
    /// IndexShard's isTimeBasedIndex, the ReadOnlyEngine's leaf sorter;
    /// the reason when it is not known (no mapping, or one cz cannot read)
    pub time_based: Result<bool, String>,
    /// the per-field similarity its searchers score with (None: the
    /// default BM25 for every field); the reason when it is not known
    pub similarity: Result<Option<Arc<core_codec_lucene::search::PerFieldSimilarity>>, String>,
}

pub struct Node {
    /// the indices of the node's data path (None when serving name=dir)
    pub indices: Option<Arc<IndicesService>>,
    /// read-only indices
    pub statics: BTreeMap<String, IndexEntry>,
    pub settings: NodeSettings,
    /// this node as the cluster sees it (DiscoveryNode)
    pub local: crate::local_node::LocalNode,
    /// what the node's searches used (UsageService's SearchUsageHolder)
    pub search_usage: crate::search_usage::SearchUsageHolder,
    /// the cross-cluster search telemetry (CCSUsageTelemetry)
    pub ccs_usage: crate::ccs_telemetry::CcsUsageTelemetry,
    /// the node's scroll contexts (SearchService)
    pub scrolls: std::sync::Arc<crate::scroll::ScrollRegistry>,
    /// the point in time contexts
    pub pits: std::sync::Arc<crate::pit::PitRegistry>,
    /// the shard request cache (IndicesService's IndicesRequestCache)
    pub request_cache: Arc<es_index::request_cache::IndicesRequestCache>,
    /// the node's task manager
    pub tasks: Arc<crate::tasks::TaskManager>,
    /// the work done under each thread pool's name
    pub thread_pools: Arc<crate::thread_pool::ThreadPools>,
    /// this node, for the queries that run actions on it
    /// (`node_client::install`)
    pub this: crate::node_client::NodeSelf,
    /// the node's connections to remote clusters (RemoteClusterService)
    pub remote_clusters: Arc<es_transport::remote::RemoteClusters>,
    /// the cluster coordination, once the transport layer starts
    pub coordinator: std::sync::OnceLock<Arc<crate::coordinator::Coordinator>>,
    /// HealthInfoCache: the health information the other nodes send to
    /// this one, the health node
    pub health_info: crate::health_node::HealthInfoCache,
}

/// The node's request cache: 1% of the heap a node of this machine would
/// get (DIVERGENCES D-0066).
/// The node's thread pools, sized for its allocated processors
pub fn node_thread_pools() -> Arc<crate::thread_pool::ThreadPools> {
    Arc::new(crate::thread_pool::ThreadPools::new(crate::thread_pool::allocated_processors()))
}

/// RestHandler.canTripCircuitBreaker: false for the handlers that override
/// it (RestMainAction, RestClusterHealthAction, RestClusterStateAction,
/// RestClusterStatsAction, RestClusterGetSettingsAction,
/// RestClusterUpdateSettingsAction, RestClusterAllocationExplainAction,
/// RestGetHealthAction, RestListTasksAction, RestCancelTasksAction,
/// RestNodesInfoAction, RestNodesStatsAction, RestNodesUsageAction,
/// RestNodesHotThreadsAction, RestNodesCapabilitiesAction,
/// RestReloadSecureSettingsAction, RestRemoteClusterInfoAction,
/// RestPrevalidateNodeRemovalAction, RestAddVotingConfigExclusionAction,
/// RestClearVotingConfigExclusionsAction, RestIndicesStatsAction,
/// RestClearIndicesCacheAction), true for every other.
fn can_trip_circuit_breaker(api: &str) -> bool {
    !matches!(
        api,
        "info"
            | "cluster.health"
            | "cluster.state"
            | "cluster.stats"
            | "cluster.get_settings"
            | "cluster.put_settings"
            | "cluster.allocation_explain"
            | "health_report"
            | "tasks.list"
            | "tasks.cancel"
            | "nodes.info"
            | "nodes.stats"
            | "nodes.usage"
            | "nodes.hot_threads"
            | "capabilities"
            | "nodes.reload_secure_settings"
            | "cluster.remote_info"
            | "_internal.prevalidate_node_removal"
            | "cluster.post_voting_config_exclusions"
            | "cluster.delete_voting_config_exclusions"
            | "indices.stats"
            | "indices.clear_cache"
    )
}

/// The bytes of a request's body on the in-flight requests breaker, given
/// back when the response is sent.
struct InFlight(i64);

impl InFlight {
    fn reserve(content_length: i64, can_trip: bool) -> Result<InFlight, EsException> {
        let breakers = es_index::breaker::service();
        if can_trip {
            breakers.add_estimate_bytes_and_maybe_break(es_index::breaker::IN_FLIGHT_REQUESTS, content_length, "<http_request>")?;
        } else {
            breakers.add_without_breaking(es_index::breaker::IN_FLIGHT_REQUESTS, content_length);
        }
        Ok(InFlight(content_length))
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        es_index::breaker::service().add_without_breaking(es_index::breaker::IN_FLIGHT_REQUESTS, -self.0);
    }
}

/// The node's circuit breakers, sized for the heap the request cache is
/// sized for.
pub fn install_breakers() {
    es_index::breaker::install(es_index::request_cache::default_heap(crate::os_probe::os_stats().mem_total));
}

pub fn node_request_cache() -> Arc<es_index::request_cache::IndicesRequestCache> {
    let heap = es_index::request_cache::default_heap(crate::os_probe::os_stats().mem_total);
    Arc::new(es_index::request_cache::IndicesRequestCache::new(heap))
}

/// The transport layer's addresses (BoundTransportAddress and
/// TransportInfo).
#[derive(Debug, Clone)]
pub struct TransportAddresses {
    pub bound: Vec<String>,
    pub publish: String,
    pub publish_address: String,
    pub host_name: String,
    pub host_address: String,
}

/// The node settings this node reads (`-E` on the command line).
#[derive(Debug, Clone)]
pub struct NodeSettings {
    /// node.name; InternalSettingsPreparer defaults it to $HOSTNAME, which
    /// the launch scripts set (from %COMPUTERNAME% on Windows)
    pub node_name: String,
    /// cluster.name (ClusterName.DEFAULT: "elasticsearch")
    pub cluster_name: String,
    /// action.destructive_requires_name (DestructiveOperations.REQUIRES_NAME_SETTING,
    /// default true); a value in the cluster settings wins
    /// (Node::destructive_requires_name)
    pub destructive_requires_name: bool,
    /// action.auto_create_index (AutoCreateIndex.AUTO_CREATE_INDEX_SETTING,
    /// default "true"); dynamic in Elasticsearch, a node setting here
    pub auto_create_index: crate::auto_create::AutoCreate,
    /// node.attr.* (the node's attributes, without the prefix)
    pub attributes: BTreeMap<String, String>,
    /// node.external_id (Node.NODE_EXTERNAL_ID_SETTING), when given; the
    /// node name stands in for it otherwise
    pub external_id: Option<String>,
    /// every setting the node was started with, as given (the node
    /// settings the nodes info API shows), path.data included
    pub given: crate::settings_xcontent::Settings,
    /// the HTTP address the node serves when its command line names one
    /// (the test form `cz-node <listen-addr> ...`); otherwise the http.*
    /// and network.* settings place it (crate::network)
    pub http_address: String,
    /// http.port, http.host, network.host and the rest of HttpTransportSettings
    /// and NetworkService's host settings
    pub http: crate::network::HttpNetworkSettings,
    /// path.data (Environment.PATH_DATA_SETTING), when given: one path
    pub data_path: Option<std::path::PathBuf>,
    /// the addresses the HTTP server bound from the settings, once bound
    pub http_addresses: Option<crate::network::HttpAddresses>,
    /// transport.port, transport.host and the rest of the transport's
    /// network settings (TransportSettings)
    pub transport: crate::network::TransportNetworkSettings,
    /// the addresses the transport layer bound, once bound: its bound
    /// addresses, its publish address as TransportInfo writes it, and the
    /// node's transport address
    pub transport_addresses: Option<TransportAddresses>,
    /// cluster.routing.allocation.disk.watermark.{low,high,flood_stage}
    /// (DiskThresholdSettings; dynamic cluster settings in Elasticsearch)
    pub disk_watermarks: crate::disk_watermarks::DiskWatermarks,
    /// path.repo (Environment.repoDirs): the roots of shared file system
    /// repositories, absolute and normalized
    pub repo_dirs: Vec<std::path::PathBuf>,
    /// path.home (Environment.PATH_HOME_SETTING), absolute and normalized:
    /// the node's home, whose `config` directory (unless the launcher's
    /// ES_PATH_CONF names another) holds the files analysis settings read
    pub home: Option<std::path::PathBuf>,
    /// the indexing_pressure.memory.* limits (IndexingPressure), against
    /// the heap the breakers also share out
    pub indexing_pressure: es_index::indexing_pressure::Limits,
    /// the indices.memory.* settings (IndexingMemoryController)
    pub indexing_memory: es_index::indexing_memory::Config,
    /// reindex.remote.whitelist and reindex.remote.blocklist
    /// (TransportReindexAction): the remote hosts a reindex may read from
    pub reindex_remote_whitelist: Vec<String>,
    pub reindex_remote_blocklist: Vec<String>,
    /// node.processors, when given
    pub processors: Option<f64>,
    /// the cluster.remote.* node settings (RemoteClusterSettings), as given
    pub remote_clusters: BTreeMap<String, es_codec::index_metadata::SettingValue>,
}

impl NodeSettings {
    /// EnvironmentAwareCommand.createEnv: the command line's -E settings,
    /// before the settings file is read. An empty value and a key given
    /// twice are usage errors (ExitCodes.USAGE).
    pub fn check_command_line(pairs: &[String]) -> Result<(), String> {
        let mut seen = std::collections::HashSet::new();
        for p in pairs {
            let Some((k, v)) = p.split_once('=') else { continue };
            if v.is_empty() {
                return Err(format!("setting [{k}] must not be empty"));
            }
            if !seen.insert(k) {
                return Err(format!("setting [{k}] set twice via command line -E"));
            }
        }
        Ok(())
    }

    /// Parse `key=value` settings. Settings this node does not implement
    /// fail, as unknown settings fail Elasticsearch's startup.
    pub fn parse(pairs: &[String]) -> Result<NodeSettings, String> {
        let mut node_name = None;
        let mut cluster_name = None;
        let mut destructive_requires_name = true;
        let mut auto_create_index = crate::auto_create::AutoCreate::default();
        let mut attributes = BTreeMap::new();
        let mut external_id = None;
        let mut given = crate::settings_xcontent::Settings::new();
        let mut disk_watermarks = crate::disk_watermarks::DiskWatermarks::default();
        let mut repo_dirs = Vec::new();
        let mut home = None;
        let mut indexing_pressure: Vec<(&str, &str)> = Vec::new();
        let mut indexing_memory: Vec<(&str, &str)> = Vec::new();
        let mut reindex_remote_whitelist = Vec::new();
        let mut reindex_remote_blocklist = Vec::new();
        let mut processors = None;
        let mut remote_clusters = BTreeMap::new();
        let mut http = crate::network::HttpNetworkSettings::default();
        let mut transport = crate::network::TransportNetworkSettings::default();
        let mut data_path = None;
        let (mut regex_enabled, mut regex_limit_factor) = (None, None);
        for (k, v) in crate::network::PLUGIN_ADDITIONAL_SETTINGS {
            given.insert(k.to_string(), es_codec::index_metadata::SettingValue::Str(v.to_string()));
        }
        for p in pairs {
            let (k, v) = p.split_once('=').ok_or_else(|| format!("setting [{p}] must be in the form key=value"))?;
            given.insert(k.to_string(), es_codec::index_metadata::SettingValue::Str(v.to_string()));
            match k {
                // Node: the node.attr. group setting, attribute values kept as given
                _ if k.starts_with("node.attr.") && k.len() > "node.attr.".len() => {
                    attributes.insert(k["node.attr.".len()..].to_string(), v.to_string());
                }
                "node.name" => node_name = Some(v.to_string()),
                "node.external_id" => external_id = Some(v.to_string()),
                "cluster.name" => cluster_name = Some(v.to_string()),
                // Setting.boolSetting: Booleans.parseBoolean, wrapped by Setting.get
                "action.destructive_requires_name" => {
                    destructive_requires_name = crate::rest::parse_boolean(v).map_err(|e| {
                        format!("Failed to parse value [{v}] for setting [{k}]: {}", e.reason)
                    })?
                }
                "action.auto_create_index" => auto_create_index = crate::auto_create::AutoCreate::parse(v)?,
                // Environment: the final settings list each root as resolved
                "path.repo" => {
                    repo_dirs = crate::repositories::repo_dirs(v);
                    let list = repo_dirs.iter().map(|d| d.display().to_string()).collect();
                    given.insert(k.to_string(), es_codec::index_metadata::SettingValue::List(list));
                }
                // Environment: the final settings hold the home as resolved
                "path.home" => {
                    let dir = es_data::environment::absolute_normalized(std::path::Path::new(v));
                    given.insert(k.to_string(), es_codec::index_metadata::SettingValue::Str(dir.display().to_string()));
                    home = Some(dir);
                }
                crate::disk_watermarks::LOW_KEY | crate::disk_watermarks::HIGH_KEY | crate::disk_watermarks::FLOOD_STAGE_KEY => {
                    disk_watermarks.set(k, v)?
                }
                _ if es_index::indexing_pressure::SETTINGS.contains(&k) => indexing_pressure.push((k, v)),
                _ if es_index::indexing_memory::SETTINGS.contains(&k) => indexing_memory.push((k, v)),
                // Setting.stringListSetting: a comma separated value
                crate::remote_reindex::WHITELIST_KEY => reindex_remote_whitelist = crate::remote_reindex::parse_list_setting(v),
                crate::remote_reindex::BLOCKLIST_KEY => reindex_remote_blocklist = crate::remote_reindex::parse_list_setting(v),
                // Painless's node settings (CompilerSettings)
                "script.painless.regex.enabled" => regex_enabled = Some(v.to_string()),
                "script.painless.regex.limit-factor" => regex_limit_factor = Some(v.to_string()),
                "node.processors" => processors = Some(crate::thread_pool::parse_node_processors(v)?),
                _ if crate::remote_clusters::is_node_setting(k) => {
                    remote_clusters.insert(k.to_string(), es_codec::index_metadata::SettingValue::Str(v.to_string()));
                }
                _ if http.accept(k, v)? => {}
                _ if transport.accept(k, v)? => {}
                _ if crate::network::accept_netty_setting(k, v)? => {}
                // a list setting: more than one data path (deprecated since
                // 7.13) is not served here
                "path.data" => {
                    let paths: Vec<&str> = v.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
                    match paths.as_slice() {
                        [one] => data_path = Some(std::path::PathBuf::from(one)),
                        [] => {}
                        _ => return Err(format!("setting [path.data] with more than one path [{v}] is not supported yet")),
                    }
                }
                _ => return Err(format!("setting [{k}] is not supported yet")),
            }
        }
        disk_watermarks.validate()?;
        crate::remote_clusters::validate_node_settings(&remote_clusters)?;
        crate::network::check_network_types(|key| match given.get(key) {
            Some(es_codec::index_metadata::SettingValue::Str(v)) => Some(v.clone()),
            _ => None,
        })?;
        painless::regex::configure(regex_enabled.as_deref(), regex_limit_factor.as_deref())?;
        // Setting.get at IndexingPressure's construction: a value that does
        // not parse fails the node's start
        let get = |key: &str| indexing_pressure.iter().rev().find(|(k, _)| *k == key).map(|(_, v)| v.to_string());
        let indexing_pressure =
            es_index::indexing_pressure::Limits::parse(&get, es_index::request_cache::default_heap(crate::os_probe::os_stats().mem_total))
                .map_err(|e| e.reason)?;
        // IndexingMemoryController's constructor
        let get = |key: &str| indexing_memory.iter().rev().find(|(k, _)| *k == key).map(|(_, v)| v.to_string());
        let indexing_memory =
            es_index::indexing_memory::Config::parse(&get, es_index::request_cache::default_heap(crate::os_probe::os_stats().mem_total))
                .map_err(|e| e.reason)?;
        let host = || std::env::var("HOSTNAME").or_else(|_| std::env::var("COMPUTERNAME")).unwrap_or_else(|_| "unknown".into());
        Ok(NodeSettings {
            node_name: node_name.unwrap_or_else(host),
            cluster_name: cluster_name.unwrap_or_else(|| "elasticsearch".into()),
            destructive_requires_name,
            auto_create_index,
            attributes,
            external_id,
            given,
            http_address: "127.0.0.1:9200".into(),
            disk_watermarks,
            repo_dirs,
            home,
            indexing_pressure,
            indexing_memory,
            reindex_remote_whitelist,
            reindex_remote_blocklist,
            processors,
            remote_clusters,
            http,
            data_path,
            http_addresses: None,
            transport,
            transport_addresses: None,
        })
    }
}

/// An index a request names.
pub enum Resolved<'a> {
    Managed(Arc<IndexService>),
    Static(&'a IndexEntry),
}

impl Resolved<'_> {
    /// The index's cluster blocks.
    pub fn blocks(&self) -> Vec<&'static ClusterBlock> {
        match self {
            Resolved::Managed(svc) => svc.blocks(),
            Resolved::Static(e) => e.blocks.clone(),
        }
    }

    pub fn uuid(&self) -> String {
        match self {
            Resolved::Managed(svc) => svc.uuid().to_string(),
            Resolved::Static(e) => e.uuid.clone(),
        }
    }
}

impl Node {
    /// Open a node data path: the indices of its persisted cluster state
    /// are writable when this node can serve them, the others are served
    /// read-only (names, UUIDs, shard counts and mappings from `_state`).
    pub fn from_data_path(
        data: &std::path::Path,
        settings: NodeSettings,
    ) -> Result<Node, Box<dyn std::error::Error + Send + Sync>> {
        // the first CPU samples, the node statistics' loads are measured from
        crate::os_probe::prime();
        // the persisted mappings' runtime fields compile their scripts
        crate::runtime_scripts::install();
        let indices = IndicesService::open(data)?;
        indices.start_scheduler();
        let mut settings = settings;
        // Environment: the final settings hold the data path absolute and
        // normalized
        let data_dir = es_data::environment::absolute_normalized(data);
        settings
            .given
            .insert("path.data".into(), es_codec::index_metadata::SettingValue::Str(data_dir.display().to_string()));
        let local = crate::local_node::LocalNode::new(indices.node_id().to_string(), &settings);
        // the allocation filters match the node as it publishes itself
        indices.set_local_node(es_index::allocation_filters::NodeView {
            id: local.id.clone(),
            name: local.name.clone(),
            host_name: local.host_name.clone(),
            host_address: local.host_address.clone(),
            publish_address: local.host_address.clone(),
            attributes: local.attributes.clone(),
        });
        // NodeJoinExecutor: the node joining the cluster it leads makes its
        // pending desired node, if any, actualized
        indices.actualize_desired_node(&local.external_id)?;
        let mut statics = BTreeMap::new();
        for (name, f) in indices.foreign() {
            let setting = |k: &str| f.metadata.pointer(&format!("/settings/{k}")).and_then(Value::as_str).map(str::to_string);
            let mut kinds = f.mapping.as_ref().map(dsl::kinds_from_mapping).unwrap_or_default();
            kinds.time_series = setting("index.mode").is_some_and(|m| m.eq_ignore_ascii_case("time_series"));
            let closed = f.metadata.get("state").and_then(Value::as_str) == Some("close");
            statics.insert(
                name.clone(),
                IndexEntry {
                    dirs: (0..f.number_of_shards).map(|i| f.path.join(i.to_string()).join("index")).collect(),
                    kinds: Some(kinds),
                    dense_vectors: f.mapping.as_ref().is_some_and(dsl::mapping_has_dense_vector),
                    synthetic_source: setting("index.mapping.source.mode")
                        .is_some_and(|m| m.eq_ignore_ascii_case("synthetic") || m.eq_ignore_ascii_case("columnar_stored")),
                    number_of_shards: f.number_of_shards,
                    replicas: setting("index.number_of_replicas").and_then(|s| s.parse().ok()).unwrap_or(1),
                    hidden: setting("index.hidden").as_deref() == Some("true"),
                    routing: f.routing.clone(),
                    uuid: f.uuid.clone(),
                    blocks: es_index::blocks::index_blocks(closed, |k| {
                        f.metadata.get("settings").and_then(|s| s.get(k)).and_then(Value::as_str)
                    }),
                    time_based: f.time_based.clone(),
                    similarity: f.similarity.clone(),
                },
            );
        }
        Ok(Node { indices: Some(indices), statics, settings, tasks: Arc::new(crate::tasks::TaskManager::new(&local.id)), thread_pools: node_thread_pools(), local, search_usage: Default::default(), ccs_usage: Default::default(), scrolls: Default::default(), pits: Default::default(), request_cache: node_request_cache(), this: Default::default(), remote_clusters: crate::remote_clusters::service(), coordinator: Default::default(), health_info: Default::default() })
    }

    pub fn resolve(&self, name: &str) -> Option<Resolved<'_>> {
        if let Some(svc) = self.indices.as_ref().and_then(|i| i.get(name)) {
            return Some(Resolved::Managed(svc));
        }
        self.statics.get(name).map(Resolved::Static)
    }

    /// Every open, non-hidden index (what `_all` expands to).
    pub fn all_visible(&self) -> Vec<Resolved<'_>> {
        let mut out: Vec<Resolved> = match &self.indices {
            Some(i) => i.all().into_iter().map(Resolved::Managed).collect(),
            None => Vec::new(),
        };
        out.extend(self.statics.values().filter(|e| !e.hidden).map(Resolved::Static));
        out
    }

    /// DestructiveOperations.destructiveRequiresName: the cluster settings'
    /// value (ClusterSettings.applySettings puts the metadata settings over
    /// the node's), else the node setting.
    pub fn destructive_requires_name(&self) -> bool {
        self.indices
            .as_ref()
            .and_then(|i| i.cluster_settings().destructive_requires_name())
            .unwrap_or(self.settings.destructive_requires_name)
    }

    /// AutoCreateIndex.getAutoCreate: the cluster settings' value of
    /// action.auto_create_index, else the node setting.
    pub fn auto_create_index(&self) -> crate::auto_create::AutoCreate {
        self.indices
            .as_ref()
            .and_then(|i| i.cluster_settings().auto_create_index())
            .unwrap_or_else(|| self.settings.auto_create_index.clone())
    }

    pub fn indices_service(&self) -> Result<&Arc<IndicesService>, EsException> {
        self.indices
            .as_ref()
            .ok_or_else(|| EsException::not_supported("index management needs a node started with --data"))
    }
}

/// rest-api-spec 9.6.0: the APIs served at a single literal path segment
/// (GET or HEAD), other than those routed above.

/// RestController.SAFELISTED_MEDIA_TYPES: the media types a browser sends
/// cross-origin without a CORS preflight
const SAFELISTED_MEDIA_TYPES: &[&str] = &["application/x-www-form-urlencoded", "multipart/form-data", "text/plain"];

/// RestController.sendContentTypeErrorMessage (getAllHeaderValues gives an
/// empty list for a missing header, so the 'is missing' wording is not
/// reached: black-box, ES answers `Content-Type header [] is not supported`)
fn content_type_not_supported(r: &RestRequest) -> Response {
    let values: Vec<&str> =
        r.headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("content-type")).map(|(_, v)| v.as_str()).collect();
    let message = format!("Content-Type header [{}] is not supported", values.join(","));
    Response::error_json(406, format!(r#"{{"error":{},"status":406}}"#, crate::json::string(&message)))
}

/// APIs cz serves at one route at least
const SERVED_APIS: &[&str] = &[
    "info", "ping", "cluster.health", "bulk", "indices.refresh", "indices.flush", "indices.forcemerge", "indices.create", "indices.rollover", "indices.shrink", "indices.split", "indices.clone",
    "indices.delete",
    "index", "create", "get", "exists", "delete", "search", "count", "explain", "indices.get_mapping", "indices.get_settings",
    "indices.get", "indices.exists", "indices.update_aliases", "indices.put_alias", "indices.delete_alias",
    "indices.get_alias", "indices.exists_alias", "indices.put_mapping", "indices.close", "indices.open",
    "cluster.put_component_template", "cluster.get_component_template", "cluster.exists_component_template",
    "ingest.put_pipeline", "ingest.get_pipeline", "ingest.delete_pipeline", "simulate.ingest", "ingest.simulate", "ingest.processor_grok",
    "cluster.delete_component_template", "indices.put_index_template", "indices.get_index_template",
    "indices.create_data_stream", "indices.get_data_stream", "indices.delete_data_stream", "indices.data_streams_stats", "indices.modify_data_stream",
    "indices.migrate_to_data_stream",
    "indices.get_data_stream_options", "indices.put_data_stream_options", "indices.delete_data_stream_options",
    "indices.get_data_lifecycle", "indices.put_data_lifecycle", "indices.delete_data_lifecycle", "indices.explain_data_lifecycle",
    "indices.get_data_stream_mappings", "indices.put_data_stream_mappings",
    "indices.get_data_stream_settings", "indices.put_data_stream_settings",
    "indices.exists_index_template", "indices.delete_index_template", "mget", "get_source", "exists_source", "update",
    "indices.put_settings", "indices.add_block", "indices.remove_block", "indices.get_field_mapping", "cluster.state",
    "nodes.info", "nodes.stats", "cluster.stats", "_internal.update_desired_nodes", "_internal.get_desired_nodes", "_internal.delete_desired_nodes",
    "cluster.post_voting_config_exclusions", "cluster.delete_voting_config_exclusions",
    "_internal.get_desired_balance", "_internal.delete_desired_balance",
    "field_caps", "cluster.get_settings", "cluster.put_settings", "synonyms.put_synonym", "synonyms.get_synonym",
    "synonyms.delete_synonym", "synonyms.get_synonyms_sets", "synonyms.put_synonym_rule", "synonyms.get_synonym_rule",
    "synonyms.delete_synonym_rule", "features.reset_features", "features.get_features", "indices.stats", "cat.help", "cat.aliases", "cat.count",
    "cat.health", "cat.templates", "cat.component_templates", "cat.indices", "indices.clear_cache", "cat.fielddata",
    "cat.shards", "cat.segments", "cat.master", "cat.nodeattrs", "cat.plugins", "cat.pending_tasks",
    "cat.repositories", "cat.snapshots", "cluster.pending_tasks", "cat.allocation", "indices.recovery",
    "cat.recovery", "cat.nodes", "tasks.list", "tasks.get", "tasks.cancel", "cat.tasks", "cat.thread_pool", "cat.circuit_breaker", "cluster.info", "indices.reload_search_analyzers", "msearch",
    "open_point_in_time", "close_point_in_time", "cluster.allocation_explain", "health_report",
    "snapshot.create_repository", "snapshot.get_repository", "snapshot.delete_repository",
    "snapshot.verify_repository", "snapshot.cleanup_repository", "snapshot.delete", "snapshot.get", "snapshot.create",
    "snapshot.restore",
    "snapshot.status",
    "snapshot.clone",
    "cluster.reroute",
    "indices.resolve_index",
    "indices.resolve_cluster",
    "cluster.remote_info",
    "indices.disk_usage",
    "indices.field_usage_stats",
    "delete_by_query",
    "update_by_query",
    "reindex",
    "reindex_rethrottle",
    "update_by_query_rethrottle",
    "delete_by_query_rethrottle",
    "capabilities",
];

/// COMPATIBILITY §5: an Elasticsearch API, or one route of it, this node
/// does not serve yet.
fn route_not_supported(route: &SpecRoute) -> EsException {
    let api = route.api;
    if SERVED_APIS.contains(&api) {
        EsException::not_supported(format!("the [{api}] API is not supported yet at [{}]", route.path))
    } else {
        EsException::not_supported(format!("the [{api}] API is not supported yet"))
    }
}


pub(crate) fn dsl_exception(e: DslError) -> EsException {
    if let Some(whole) = e.exception {
        return *whole;
    }
    let exception = |kind: &str, reason: String, cause: Option<EsException>| {
        let mut out = EsException::new(kind, reason, 400);
        out.is_elasticsearch = !es_index::errors::is_java_exception(kind);
        // reflection's InvocationTargetException has no message
        out.null_reason = kind == "invocation_target_exception";
        out.caused_by = cause.map(Box::new);
        out
    };
    // SearchExecutionContext.toQuery's QueryShardException over what the
    // field type threw
    let thrown = e.to_query_cause.map(|kind| (kind, e.reason.strip_prefix("failed to create query: ").unwrap_or(&e.reason).to_string()));
    let causes: Vec<(&str, String)> = thrown.into_iter().chain(e.caused_by).collect();
    let cause = causes.into_iter().rev().fold(None, |inner, (kind, reason)| Some(exception(kind, reason, inner)));
    exception(e.kind, e.reason, cause)
}

/// RestController.ELASTIC_PRODUCT_HTTP_HEADER and its value: every
/// response names the product, which the official clients (8 and later)
/// check before they accept a server. A wire-contract value, sent as
/// Elasticsearch sends it (AGENTS.md 5.5).
pub const ELASTIC_PRODUCT_HTTP_HEADER: &str = "X-elastic-product";
pub const ELASTIC_PRODUCT_HTTP_HEADER_VALUE: &str = "Elasticsearch";

/// HttpUtils.HTTP_DATE_FORMATTER (`EEE, dd MMM yyyy HH:mm:ss 'GMT'`,
/// English, UTC) applied to a time in seconds since the epoch.
pub(crate) fn http_date(epoch_seconds: i64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let days = epoch_seconds.div_euclid(86_400);
    let secs = epoch_seconds.rem_euclid(86_400);
    // the proleptic Gregorian date of a day count (civil_from_days)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{}, {:02} {} {} {:02}:{:02}:{:02} GMT",
        DAYS[days.rem_euclid(7) as usize],
        day,
        MONTHS[(month - 1) as usize],
        year,
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

impl Node {
    /// RestController.dispatchRequest and DefaultRestChannel.sendResponse:
    /// whatever answers the request, the response carries, in this order,
    /// the request's X-Opaque-Id, the handler's own headers, the thread
    /// context's response headers (X-elastic-product, then the deprecation
    /// warnings of HeaderWarning), the date, and the
    /// content type. RestResponse.filterHeaders keeps the context's headers
    /// off a 401 or 403.
    pub fn handle(&self, req: Request) -> Response {
        let opaque = req.header(crate::tasks::X_OPAQUE_ID).map(str::to_string);
        // the request headers of the thread context the dot-prefix
        // validation reads
        crate::dot_prefix::set_product_origin(
            req.header("X-elastic-product-origin").is_some_and(|v| v.chars().any(|c| !c.is_whitespace())),
        );
        es_data::header_warning::set_build(crate::root::VERSION_NUMBER, crate::root::BUILD_HASH);
        // a fresh thread context for the request
        let _ = es_data::header_warning::take_warnings();
        let _ = es_data::analysis_filters::take_failure();
        crate::resolver::set_handler_system_access(false);
        let mut resp = self.handle_request(req);
        // an analysis script that failed where no caller took the failure
        // (a query's analysis): the request fails with it (D-0115)
        if let Some(e) = es_data::analysis_filters::take_failure() {
            if (200..300).contains(&resp.status) {
                resp = error_response(&es_index::settings::analysis_exception(e));
            }
        }
        let warnings = es_data::header_warning::take_warnings();
        if resp.close_without_reply {
            return resp;
        }
        let content_type = resp
            .headers
            .iter()
            .position(|(k, _)| k.eq_ignore_ascii_case("content-type"))
            .map(|i| resp.headers.remove(i));
        if let Some(opaque) = opaque {
            resp.headers.insert(0, (crate::tasks::X_OPAQUE_ID.to_string(), opaque));
        }
        if resp.status != 401 && resp.status != 403 {
            resp.headers.push((ELASTIC_PRODUCT_HTTP_HEADER.to_string(), ELASTIC_PRODUCT_HTTP_HEADER_VALUE.to_string()));
            resp.headers.extend(warnings.into_iter().map(|w| ("Warning".to_string(), w)));
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        resp.headers.push(("date".to_string(), http_date(now)));
        resp.headers.extend(content_type);
        resp
    }

    fn handle_request(&self, req: Request) -> Response {
        let raw_uri = req.raw_uri.clone();
        let method = req.method.clone();
        let mut r = match RestRequest::from_http(req) {
            Ok(r) => r,
            Err(e) => return error_response(&e),
        };
        if r.close_connection {
            return Response::close_without_reply();
        }
        // AbstractRestChannel.newBuilder picks the response format; this
        // node renders JSON and YAML (CBOR and Smile are not served)
        let (response_type, by_format, content_type) = r.response_media_type();
        let yaml = response_type.canonical() == XContentType::Yaml;
        if response_type.canonical() != XContentType::Json && !yaml {
            let what = match by_format {
                true => format!("format={}", r.peek_param("format").unwrap_or_default()),
                false => response_type.media_type_without_parameters().to_string(),
            };
            return error_response(&EsException::not_supported(format!("[{what}] responses are not supported yet")));
        }
        // a panic is a bug of this node: answer it as Elasticsearch answers
        // an unexpected exception (500) instead of dropping the connection.
        // Locks it held stay poisoned: requests needing them fail the same
        // way until restart, which keeps a half-done change from being
        // built on.
        let raw_path = raw_uri.split_once('?').map_or(raw_uri.as_str(), |(p, _)| p);
        // RestController.dispatchBadRequest answers a request whose headers
        // failed before any route is looked up
        let bad_request = r.bad_request.take();
        // ActionModule.copyRequestHeadersToThreadContext: a single-valued
        // header given twice with different values fails the request
        let bad_request = bad_request.or_else(|| crate::tasks::task_headers(&r.headers).err());
        // the route's statistics, once its response channel exists
        let mut route_start = None;
        let dispatched = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match bad_request {
            Some(bad) => error_response(&bad),
            None => match crate::router::route(&method, raw_path) {
                // RestKnnSearchAction's routes exist for REST API version 8
                // only: another version finds no handler
                Routed::Api(route) if route.api == "knn_search" && r.media.rest_api_version != Some(8) => {
                    no_handler(&raw_uri, &method)
                }
                Routed::Api(route) => {
                    self.dispatch(&mut r, route, &mut route_start, false).unwrap_or_else(|e| error_response(&e))
                }
                Routed::NotAllowed(valid) => crate::router::method_not_allowed(&raw_uri, &method, &valid),
                Routed::Options(valid) => crate::router::options(&valid),
                Routed::NoHandler => no_handler(&raw_uri, &method),
                Routed::BadPath(message, valid) => crate::router::bad_path(&message, &valid),
            },
        }));
        let mut resp = match dispatched {
            Ok(resp) => resp,
            Err(panic) => {
                let what = panic
                    .downcast_ref::<String>()
                    .map(String::as_str)
                    .or_else(|| panic.downcast_ref::<&str>().copied())
                    .unwrap_or("unknown panic");
                error_response(&EsException::internal(format!("internal error: {what}")))
            }
        };
        // AbstractRestChannel: ?pretty lays out every response it builds,
        // errors included; a response with no XContent body (OPTIONS, or
        // the text of a cat API) has nothing to lay out
        let text_body =
            resp.headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("content-type") && v.starts_with("text/plain"));
        // the XContent builder of a response filters it by the request's
        // filter_path; an error builder does not
        if let Some(filter_path) = r.param("filter_path") {
            if !resp.unfiltered && !resp.close_without_reply && !resp.body.is_empty() && !text_body {
                match crate::filter_path::ResponseFilter::new(&filter_path) {
                    Ok(filter) => {
                        // a handler that lays out its own response (the
                        // main action) keeps its layout
                        let laid_out = resp.body.starts_with("{\n") || resp.body.starts_with("[\n");
                        resp.body = filter.apply(&resp.body);
                        if laid_out && !r.pretty_requested() {
                            resp.body = crate::json::pretty(&resp.body);
                        }
                    }
                    Err(e) => resp = error_response(&e),
                }
            }
        }
        let has_content_type = resp.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type"));
        if yaml && !has_content_type && !resp.close_without_reply && !resp.body.is_empty() {
            // the response's XContent written by the YAML generator (which
            // has no pretty layout of its own)
            if let Some(body) = crate::yaml_out::from_json(&resp.body) {
                resp.body = body;
            }
        } else if r.pretty_requested() && !resp.close_without_reply && !resp.body.is_empty() && !text_body {
            resp.body = crate::json::pretty_copied(&resp.body);
        }
        // ResourceHandlingHttpChannel.sendResponse: the route's request, the
        // response as sent and the time since the channel was made
        if let Some(start) = route_start {
            crate::http_stats::tracker().route_response(start, resp.body.len() as i64);
        }
        if !resp.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")) {
            resp.headers.push(("content-type".to_string(), content_type));
        }
        resp
    }

    /// Whether cz has a handler for the route a request with this method
    /// and (decoded) path reaches: the dispatch below, stopped once it has
    /// found the handler, before anything runs.
    pub(crate) fn serves(&self, method: &str, path: &str, route: &'static SpecRoute) -> bool {
        let mut r = RestRequest::probe(method, path);
        self.dispatch(&mut r, route, &mut None, true).is_ok()
    }

    /// RestController: the router names the route Elasticsearch runs; the
    /// handler cz has for it binds the path parameters and runs. A route
    /// cz has no handler for answers feature_not_supported naming its API.
    /// A probe stops once the handler is found.
    fn dispatch(
        &self,
        r: &mut RestRequest,
        route: &'static SpecRoute,
        route_start: &mut Option<crate::http_stats::RouteStart>,
        probe: bool,
    ) -> Result<Response, EsException> {
        let segs = r.segments.clone();
        let s: Vec<&str> = segs.iter().map(String::as_str).collect();
        let method = r.method.clone();
        let bind = |r: &mut RestRequest, names: &[(&str, &str)]| {
            for (k, v) in names {
                r.set_path_param(k, v);
            }
        };
        let head = method == "HEAD";
        type H<'n> = Box<dyn FnOnce(&RestRequest) -> Result<Response, EsException> + 'n>;
        let (api, handler): (&str, H) = match (method.as_str(), s.as_slice()) {
            ("GET" | "HEAD", []) => (if head { "ping" } else { "info" }, Box::new(|r| crate::root::main_action(self, r))),
            // RestResolveClusterAction
            ("GET", ["_resolve", "cluster"]) if route.api == "indices.resolve_cluster" => {
                ("indices.resolve_cluster", Box::new(|r| crate::resolve_index::resolve_cluster(self, r)))
            }
            ("GET", ["_resolve", "cluster", name]) if route.api == "indices.resolve_cluster" => {
                bind(r, &[("name", name)]);
                ("indices.resolve_cluster", Box::new(|r| crate::resolve_index::resolve_cluster(self, r)))
            }
            // RestResolveIndexAction
            ("GET", ["_resolve", "index", name]) if route.api == "indices.resolve_index" => {
                bind(r, &[("name", name)]);
                ("indices.resolve_index", Box::new(|r| crate::resolve_index::resolve_index(self, r)))
            }
            // RestSimulateIngestAction
            ("GET" | "POST", ["_ingest", "_simulate"]) if route.api == "simulate.ingest" => {
                ("simulate.ingest", Box::new(|r| crate::ingest::simulate_ingest(self, r)))
            }
            ("GET" | "POST", ["_ingest", index, "_simulate"]) if route.api == "simulate.ingest" => {
                bind(r, &[("index", index)]);
                ("simulate.ingest", Box::new(|r| crate::ingest::simulate_ingest(self, r)))
            }
            // RestSimulatePipelineAction
            ("GET" | "POST", ["_ingest", "pipeline", "_simulate"]) if route.api == "ingest.simulate" => {
                ("ingest.simulate", Box::new(|r| crate::ingest_simulate::simulate_pipeline(self, r)))
            }
            ("GET" | "POST", ["_ingest", "pipeline", id, "_simulate"]) if route.api == "ingest.simulate" => {
                bind(r, &[("id", id)]);
                ("ingest.simulate", Box::new(|r| crate::ingest_simulate::simulate_pipeline(self, r)))
            }
            // RestPutPipelineAction, RestGetPipelineAction, RestDeletePipelineAction
            ("PUT", ["_ingest", "pipeline", id]) if route.api == "ingest.put_pipeline" => {
                bind(r, &[("id", id)]);
                ("ingest.put_pipeline", Box::new(|r| crate::ingest::put_pipeline(self, r)))
            }
            // GrokProcessorGetAction.RestAction
            ("GET", ["_ingest", "processor", "grok"]) if route.api == "ingest.processor_grok" => {
                ("ingest.processor_grok", Box::new(crate::grok::get_patterns))
            }
            ("GET", ["_ingest", "pipeline"]) if route.api == "ingest.get_pipeline" => {
                ("ingest.get_pipeline", Box::new(|r| crate::ingest::get_pipeline(self, r)))
            }
            ("GET", ["_ingest", "pipeline", id]) if route.api == "ingest.get_pipeline" => {
                bind(r, &[("id", id)]);
                ("ingest.get_pipeline", Box::new(|r| crate::ingest::get_pipeline(self, r)))
            }
            ("DELETE", ["_ingest", "pipeline", id]) if route.api == "ingest.delete_pipeline" => {
                bind(r, &[("id", id)]);
                ("ingest.delete_pipeline", Box::new(|r| crate::ingest::delete_pipeline(self, r)))
            }
            // RestPutStoredScriptAction, RestGetStoredScriptAction,
            // RestDeleteStoredScriptAction
            ("PUT" | "POST", ["_scripts", id]) if route.api == "put_script" => {
                bind(r, &[("id", id)]);
                ("put_script", Box::new(|r| crate::stored_scripts::put_script(self, r)))
            }
            ("PUT" | "POST", ["_scripts", id, context]) if route.api == "put_script" => {
                bind(r, &[("id", id), ("context", context)]);
                ("put_script", Box::new(|r| crate::stored_scripts::put_script(self, r)))
            }
            // PainlessExecuteAction.RestAction
            ("GET" | "POST", ["_scripts", "painless", "_execute"]) if route.api == "scripts_painless_execute" => {
                ("scripts_painless_execute", Box::new(|r| crate::painless_execute::execute(self, r)))
            }
            // RestGetScriptContextAction, RestGetScriptLanguageAction
            ("GET", ["_script_context"]) => ("get_script_context", Box::new(crate::script_info::get_script_context)),
            ("GET", ["_script_language"]) => ("get_script_languages", Box::new(crate::script_info::get_script_languages)),
            ("GET", ["_scripts", id]) if route.api == "get_script" => {
                bind(r, &[("id", id)]);
                ("get_script", Box::new(|r| crate::stored_scripts::get_script(self, r)))
            }
            ("DELETE", ["_scripts", id]) if route.api == "delete_script" => {
                bind(r, &[("id", id)]);
                ("delete_script", Box::new(|r| crate::stored_scripts::delete_script(self, r)))
            }
            // RestPutComponentTemplateAction, RestGetComponentTemplateAction,
            // RestDeleteComponentTemplateAction
            ("PUT" | "POST", ["_component_template", name]) if route.api == "cluster.put_component_template" => {
                bind(r, &[("name", name)]);
                ("cluster.put_component_template", Box::new(|r| crate::templates::put_component_template(self, r)))
            }
            ("GET", ["_component_template"]) if route.api == "cluster.get_component_template" => {
                ("cluster.get_component_template", Box::new(|r| crate::templates::get_component_template(self, r, false)))
            }
            ("GET" | "HEAD", ["_component_template", name])
                if matches!(route.api, "cluster.get_component_template" | "cluster.exists_component_template") =>
            {
                bind(r, &[("name", name)]);
                (route.api, Box::new(move |r| crate::templates::get_component_template(self, r, head)))
            }
            ("DELETE", ["_component_template", name]) if route.api == "cluster.delete_component_template" => {
                bind(r, &[("name", name)]);
                ("cluster.delete_component_template", Box::new(|r| crate::templates::delete_component_template(self, r)))
            }
            // RestSimulateIndexTemplateAction, RestSimulateTemplateAction
            ("POST", ["_index_template", "_simulate_index", name]) if route.api == "indices.simulate_index_template" => {
                bind(r, &[("name", name)]);
                ("indices.simulate_index_template", Box::new(|r| crate::simulate_templates::simulate_index_template(self, r)))
            }
            ("POST", ["_index_template", "_simulate"]) if route.api == "indices.simulate_template" => {
                ("indices.simulate_template", Box::new(|r| crate::simulate_templates::simulate_template(self, r)))
            }
            ("POST", ["_index_template", "_simulate", name]) if route.api == "indices.simulate_template" => {
                bind(r, &[("name", name)]);
                ("indices.simulate_template", Box::new(|r| crate::simulate_templates::simulate_template(self, r)))
            }
            // RestPutComposableIndexTemplateAction, RestGetComposableIndexTemplateAction,
            // RestDeleteComposableIndexTemplateAction
            ("PUT" | "POST", ["_index_template", name]) if route.api == "indices.put_index_template" => {
                bind(r, &[("name", name)]);
                ("indices.put_index_template", Box::new(|r| crate::templates::put_index_template(self, r)))
            }
            ("GET", ["_index_template"]) if route.api == "indices.get_index_template" => {
                ("indices.get_index_template", Box::new(|r| crate::templates::get_index_template(self, r, false)))
            }
            ("GET" | "HEAD", ["_index_template", name])
                if matches!(route.api, "indices.get_index_template" | "indices.exists_index_template") =>
            {
                bind(r, &[("name", name)]);
                (route.api, Box::new(move |r| crate::templates::get_index_template(self, r, head)))
            }
            ("DELETE", ["_index_template", name]) if route.api == "indices.delete_index_template" => {
                bind(r, &[("name", name)]);
                ("indices.delete_index_template", Box::new(|r| crate::templates::delete_index_template(self, r)))
            }
            // RestPutIndexTemplateAction, RestGetIndexTemplateAction,
            // RestDeleteIndexTemplateAction
            ("PUT" | "POST", ["_template", name]) if route.api == "indices.put_template" => {
                bind(r, &[("name", name)]);
                ("indices.put_template", Box::new(|r| crate::legacy_templates::put_template(self, r)))
            }
            ("GET", ["_template"]) if route.api == "indices.get_template" => {
                ("indices.get_template", Box::new(|r| crate::legacy_templates::get_templates(self, r, false)))
            }
            ("GET" | "HEAD", ["_template", name]) if matches!(route.api, "indices.get_template" | "indices.exists_template") => {
                bind(r, &[("name", name)]);
                (route.api, Box::new(move |r| crate::legacy_templates::get_templates(self, r, head)))
            }
            ("DELETE", ["_template", name]) if route.api == "indices.delete_template" => {
                bind(r, &[("name", name)]);
                ("indices.delete_template", Box::new(|r| crate::legacy_templates::delete_template(self, r)))
            }
            // RestIndicesAliasesAction, RestIndexPutAliasAction,
            // RestIndexDeleteAliasesAction, RestGetAliasesAction
            ("POST", ["_aliases"]) if route.api == "indices.update_aliases" => {
                ("indices.update_aliases", Box::new(|r| crate::aliases::update_aliases(self, r)))
            }
            ("PUT" | "POST", [index, "_alias" | "_aliases", name]) if route.api == "indices.put_alias" => {
                bind(r, &[("index", index), ("name", name)]);
                ("indices.put_alias", Box::new(|r| crate::aliases::put_alias(self, r)))
            }
            ("PUT" | "POST", ["_alias" | "_aliases", name]) if route.api == "indices.put_alias" => {
                bind(r, &[("name", name)]);
                ("indices.put_alias", Box::new(|r| crate::aliases::put_alias(self, r)))
            }
            ("PUT", [index, "_alias" | "_aliases"]) if route.api == "indices.put_alias" => {
                bind(r, &[("index", index)]);
                ("indices.put_alias", Box::new(|r| crate::aliases::put_alias(self, r)))
            }
            ("PUT", ["_alias"]) if route.api == "indices.put_alias" => {
                ("indices.put_alias", Box::new(|r| crate::aliases::put_alias(self, r)))
            }
            ("DELETE", [index, "_alias" | "_aliases", name]) if route.api == "indices.delete_alias" => {
                bind(r, &[("index", index), ("name", name)]);
                ("indices.delete_alias", Box::new(|r| crate::aliases::delete_alias(self, r)))
            }
            ("GET" | "HEAD", ["_alias" | "_aliases"]) if route.api.ends_with("_alias") => {
                (route.api, Box::new(move |r| crate::aliases::get_alias(self, r, head)))
            }
            ("GET" | "HEAD", ["_alias", name]) if route.api.ends_with("_alias") => {
                bind(r, &[("name", name)]);
                (route.api, Box::new(move |r| crate::aliases::get_alias(self, r, head)))
            }
            ("GET" | "HEAD", [index, "_alias"]) if route.api.ends_with("_alias") => {
                bind(r, &[("index", index)]);
                (route.api, Box::new(move |r| crate::aliases::get_alias(self, r, head)))
            }
            ("GET" | "HEAD", [index, "_alias", name]) if route.api.ends_with("_alias") => {
                bind(r, &[("index", index), ("name", name)]);
                (route.api, Box::new(move |r| crate::aliases::get_alias(self, r, head)))
            }
            // RestClusterStateAction
            ("GET", ["_cluster", "state"]) => ("cluster.state", Box::new(|r| crate::cluster_state::cluster_state(self, r))),
            ("GET", ["_cluster", "state", metric]) => {
                bind(r, &[("metric", metric)]);
                ("cluster.state", Box::new(|r| crate::cluster_state::cluster_state(self, r)))
            }
            ("GET", ["_cluster", "state", metric, indices]) => {
                bind(r, &[("metric", metric), ("indices", indices)]);
                ("cluster.state", Box::new(|r| crate::cluster_state::cluster_state(self, r)))
            }
            // RestClusterGetSettingsAction, RestClusterUpdateSettingsAction
            ("GET", ["_cluster", "settings"]) => {
                ("cluster.get_settings", Box::new(|r| crate::cluster_settings::get_cluster_settings(self, r)))
            }
            ("PUT", ["_cluster", "settings"]) => {
                ("cluster.put_settings", Box::new(|r| crate::cluster_settings::put_cluster_settings(self, r)))
            }
            // the synonyms REST actions (rest/action/synonyms)
            ("GET", ["_synonyms"]) => ("synonyms.get_synonyms_sets", Box::new(|r| crate::synonyms::get_synonyms_sets(self, r))),
            ("PUT", ["_synonyms", id]) => {
                bind(r, &[("id", id)]);
                ("synonyms.put_synonym", Box::new(|r| crate::synonyms::put_synonym(self, r)))
            }
            ("GET", ["_synonyms", id]) => {
                bind(r, &[("id", id)]);
                ("synonyms.get_synonym", Box::new(|r| crate::synonyms::get_synonym(self, r)))
            }
            ("DELETE", ["_synonyms", id]) => {
                bind(r, &[("id", id)]);
                ("synonyms.delete_synonym", Box::new(|r| crate::synonyms::delete_synonym(self, r)))
            }
            ("PUT", ["_synonyms", set_id, rule_id]) => {
                bind(r, &[("set_id", set_id), ("rule_id", rule_id)]);
                ("synonyms.put_synonym_rule", Box::new(|r| crate::synonyms::put_synonym_rule(self, r)))
            }
            ("GET", ["_synonyms", set_id, rule_id]) => {
                bind(r, &[("set_id", set_id), ("rule_id", rule_id)]);
                ("synonyms.get_synonym_rule", Box::new(|r| crate::synonyms::get_synonym_rule(self, r)))
            }
            ("DELETE", ["_synonyms", set_id, rule_id]) => {
                bind(r, &[("set_id", set_id), ("rule_id", rule_id)]);
                ("synonyms.delete_synonym_rule", Box::new(|r| crate::synonyms::delete_synonym_rule(self, r)))
            }
            // RestSnapshottableFeaturesAction
            ("GET", ["_features"]) => ("features.get_features", Box::new(|r| crate::features::get_features(self, r))),
            // RestResetFeatureStateAction
            ("POST", ["_features", "_reset"]) => {
                ("features.reset_features", Box::new(|r| crate::features::reset_features(self, r)))
            }
            // RestUpdateDesiredNodesAction, RestGetDesiredNodesAction,
            // RestDeleteDesiredNodesAction
            ("PUT", ["_internal", "desired_nodes", history_id, version]) if route.api == "_internal.update_desired_nodes" => {
                bind(r, &[("history_id", history_id), ("version", version)]);
                ("_internal.update_desired_nodes", Box::new(|r| crate::desired_nodes::update_desired_nodes(self, r)))
            }
            ("GET", ["_internal", "desired_nodes", "_latest"]) if route.api == "_internal.get_desired_nodes" => {
                ("_internal.get_desired_nodes", Box::new(|r| crate::desired_nodes::get_desired_nodes(self, r)))
            }
            // RestAddVotingConfigExclusionAction, RestClearVotingConfigExclusionsAction
            ("POST", ["_cluster", "voting_config_exclusions"]) if route.api == "cluster.post_voting_config_exclusions" => {
                ("cluster.post_voting_config_exclusions", Box::new(|r| crate::voting_exclusions::add_voting_config_exclusions(self, r)))
            }
            ("DELETE", ["_cluster", "voting_config_exclusions"]) if route.api == "cluster.delete_voting_config_exclusions" => {
                ("cluster.delete_voting_config_exclusions", Box::new(|r| crate::voting_exclusions::clear_voting_config_exclusions(self, r)))
            }
            ("DELETE", ["_internal", "desired_nodes"]) if route.api == "_internal.delete_desired_nodes" => {
                ("_internal.delete_desired_nodes", Box::new(|r| crate::desired_nodes::delete_desired_nodes(self, r)))
            }
            // RestGetDesiredBalanceAction, RestDeleteDesiredBalanceAction
            ("GET", ["_internal", "desired_balance"]) if route.api == "_internal.get_desired_balance" => {
                ("_internal.get_desired_balance", Box::new(|r| crate::desired_balance::get_desired_balance(self, r)))
            }
            ("DELETE", ["_internal", "desired_balance"]) if route.api == "_internal.delete_desired_balance" => {
                ("_internal.delete_desired_balance", Box::new(|r| crate::desired_balance::delete_desired_balance(self, r)))
            }
            // RestClusterStatsAction
            ("GET", ["_cluster", "stats"]) if route.api == "cluster.stats" => {
                ("cluster.stats", Box::new(|r| crate::cluster_stats::cluster_stats(self, r)))
            }
            ("GET", ["_cluster", "stats", "nodes", node_id]) if route.api == "cluster.stats" => {
                bind(r, &[("nodeId", node_id)]);
                ("cluster.stats", Box::new(|r| crate::cluster_stats::cluster_stats(self, r)))
            }
            // RestNodesStatsAction
            ("GET", ["_nodes", "stats"]) if route.api == "nodes.stats" => {
                ("nodes.stats", Box::new(|r| crate::nodes_stats::nodes_stats(self, r)))
            }
            ("GET", ["_nodes", node_id, "stats"]) if route.api == "nodes.stats" => {
                bind(r, &[("nodeId", node_id)]);
                ("nodes.stats", Box::new(|r| crate::nodes_stats::nodes_stats(self, r)))
            }
            ("GET", ["_nodes", "stats", metric]) if route.api == "nodes.stats" => {
                bind(r, &[("metric", metric)]);
                ("nodes.stats", Box::new(|r| crate::nodes_stats::nodes_stats(self, r)))
            }
            ("GET", ["_nodes", node_id, "stats", metric]) if route.api == "nodes.stats" => {
                bind(r, &[("nodeId", node_id), ("metric", metric)]);
                ("nodes.stats", Box::new(|r| crate::nodes_stats::nodes_stats(self, r)))
            }
            ("GET", ["_nodes", "stats", metric, index_metric]) if route.api == "nodes.stats" => {
                bind(r, &[("metric", metric), ("index_metric", index_metric)]);
                ("nodes.stats", Box::new(|r| crate::nodes_stats::nodes_stats(self, r)))
            }
            ("GET", ["_nodes", node_id, "stats", metric, index_metric]) if route.api == "nodes.stats" => {
                bind(r, &[("nodeId", node_id), ("metric", metric), ("index_metric", index_metric)]);
                ("nodes.stats", Box::new(|r| crate::nodes_stats::nodes_stats(self, r)))
            }
            // RestMigrateToDataStreamAction
            ("POST", ["_data_stream", "_migrate", name]) if route.api == "indices.migrate_to_data_stream" => {
                bind(r, &[("name", name)]);
                ("indices.migrate_to_data_stream", Box::new(|r| crate::data_streams::migrate_to_data_stream(self, r)))
            }
            // RestCreateDataStreamAction
            ("PUT", ["_data_stream", name]) if route.api == "indices.create_data_stream" => {
                bind(r, &[("name", name)]);
                ("indices.create_data_stream", Box::new(|r| crate::data_streams::create_data_stream(self, r)))
            }
            // RestModifyDataStreamsAction
            ("POST", ["_data_stream", "_modify"]) if route.api == "indices.modify_data_stream" => {
                ("indices.modify_data_stream", Box::new(|r| crate::modify_data_stream::modify_data_stream(self, r)))
            }
            // RestDataStreamsStatsAction
            ("GET", ["_data_stream", "_stats"]) if route.api == "indices.data_streams_stats" => {
                ("indices.data_streams_stats", Box::new(|r| crate::data_streams_stats::data_streams_stats(self, r)))
            }
            ("GET", ["_data_stream", name, "_stats"]) if route.api == "indices.data_streams_stats" => {
                bind(r, &[("name", name)]);
                ("indices.data_streams_stats", Box::new(|r| crate::data_streams_stats::data_streams_stats(self, r)))
            }
            // RestGetDataStreamsAction, RestDeleteDataStreamAction
            ("GET", ["_data_stream"]) if route.api == "indices.get_data_stream" => {
                ("indices.get_data_stream", Box::new(|r| crate::data_streams::get_data_streams(self, r)))
            }
            ("GET", ["_data_stream", name]) if route.api == "indices.get_data_stream" => {
                bind(r, &[("name", name)]);
                ("indices.get_data_stream", Box::new(|r| crate::data_streams::get_data_streams(self, r)))
            }
            ("DELETE", ["_data_stream", name]) if route.api == "indices.delete_data_stream" => {
                bind(r, &[("name", name)]);
                ("indices.delete_data_stream", Box::new(|r| crate::data_streams::delete_data_streams(self, r)))
            }
            // RestGetDataStreamOptionsAction, RestPutDataStreamOptionsAction,
            // RestDeleteDataStreamOptionsAction
            ("GET", ["_data_stream", name, "_options"]) if route.api == "indices.get_data_stream_options" => {
                bind(r, &[("name", name)]);
                ("indices.get_data_stream_options", Box::new(|r| crate::data_stream_options::get_data_stream_options(self, r)))
            }
            ("PUT", ["_data_stream", name, "_options"]) if route.api == "indices.put_data_stream_options" => {
                bind(r, &[("name", name)]);
                ("indices.put_data_stream_options", Box::new(|r| crate::data_stream_options::put_data_stream_options(self, r)))
            }
            ("DELETE", ["_data_stream", name, "_options"]) if route.api == "indices.delete_data_stream_options" => {
                bind(r, &[("name", name)]);
                ("indices.delete_data_stream_options", Box::new(|r| crate::data_stream_options::delete_data_stream_options(self, r)))
            }
            // RestGetDataStreamLifecycleAction, RestPutDataStreamLifecycleAction,
            // RestDeleteDataStreamLifecycleAction, RestExplainDataStreamLifecycleAction
            ("GET", ["_data_stream", name, "_lifecycle"]) if route.api == "indices.get_data_lifecycle" => {
                bind(r, &[("name", name)]);
                ("indices.get_data_lifecycle", Box::new(|r| crate::data_stream_lifecycle::get_data_lifecycle(self, r)))
            }
            ("PUT", ["_data_stream", name, "_lifecycle"]) if route.api == "indices.put_data_lifecycle" => {
                bind(r, &[("name", name)]);
                ("indices.put_data_lifecycle", Box::new(|r| crate::data_stream_lifecycle::put_data_lifecycle(self, r)))
            }
            ("DELETE", ["_data_stream", name, "_lifecycle"]) if route.api == "indices.delete_data_lifecycle" => {
                bind(r, &[("name", name)]);
                ("indices.delete_data_lifecycle", Box::new(|r| crate::data_stream_lifecycle::delete_data_lifecycle(self, r)))
            }
            ("GET", [index, "_lifecycle", "explain"]) if route.api == "indices.explain_data_lifecycle" => {
                bind(r, &[("index", index)]);
                ("indices.explain_data_lifecycle", Box::new(|r| crate::data_stream_lifecycle::explain_data_lifecycle(self, r)))
            }
            // RestGetDataStreamMappingsAction, RestUpdateDataStreamMappingsAction
            ("GET", ["_data_stream", name, "_mappings"]) if route.api == "indices.get_data_stream_mappings" => {
                bind(r, &[("name", name)]);
                ("indices.get_data_stream_mappings", Box::new(|r| crate::data_stream_mappings::get_data_stream_mappings(self, r)))
            }
            ("PUT", ["_data_stream", name, "_mappings"]) if route.api == "indices.put_data_stream_mappings" => {
                bind(r, &[("name", name)]);
                ("indices.put_data_stream_mappings", Box::new(|r| crate::data_stream_mappings::put_data_stream_mappings(self, r)))
            }
            // RestGetDataStreamSettingsAction, RestUpdateDataStreamSettingsAction
            ("GET", ["_data_stream", name, "_settings"]) if route.api == "indices.get_data_stream_settings" => {
                bind(r, &[("name", name)]);
                ("indices.get_data_stream_settings", Box::new(|r| crate::data_stream_settings::get_data_stream_settings(self, r)))
            }
            ("PUT", ["_data_stream", name, "_settings"]) if route.api == "indices.put_data_stream_settings" => {
                bind(r, &[("name", name)]);
                ("indices.put_data_stream_settings", Box::new(|r| crate::data_stream_settings::put_data_stream_settings(self, r)))
            }
            // RestAnalyzeIndexDiskUsageAction
            ("POST", [index, "_disk_usage"]) if route.api == "indices.disk_usage" => {
                bind(r, &[("index", index)]);
                ("indices.disk_usage", Box::new(|r| crate::disk_usage::analyze_disk_usage(self, r)))
            }
            // RestNodesCapabilitiesAction
            ("GET", ["_capabilities"]) if route.api == "capabilities" => {
                ("capabilities", Box::new(|r| crate::capabilities::capabilities(self, r)))
            }
            // RestRemoteClusterInfoAction
            ("GET", ["_remote", "info"]) if route.api == "cluster.remote_info" => {
                ("cluster.remote_info", Box::new(|r| crate::remote_info::remote_info(self, r)))
            }
            // RestNodesHotThreadsAction
            ("GET", ["_nodes", "hot_threads"]) if route.api == "nodes.hot_threads" => {
                ("nodes.hot_threads", Box::new(crate::hot_threads::hot_threads))
            }
            ("GET", ["_nodes", node_id, "hot_threads"]) if route.api == "nodes.hot_threads" => {
                bind(r, &[("nodeId", node_id)]);
                ("nodes.hot_threads", Box::new(crate::hot_threads::hot_threads))
            }
            // RestReloadSecureSettingsAction
            ("POST", ["_nodes", "reload_secure_settings"]) if route.api == "nodes.reload_secure_settings" => {
                ("nodes.reload_secure_settings", Box::new(|r| crate::reload_secure_settings::reload_secure_settings(self, r)))
            }
            ("POST", ["_nodes", node_id, "reload_secure_settings"]) if route.api == "nodes.reload_secure_settings" => {
                bind(r, &[("nodeId", node_id)]);
                ("nodes.reload_secure_settings", Box::new(|r| crate::reload_secure_settings::reload_secure_settings(self, r)))
            }
            // RestNodesInfoAction (`/_nodes/{nodeId}` takes metrics too)
            ("GET", ["_nodes"]) if route.api == "nodes.info" => {
                ("nodes.info", Box::new(|r| crate::nodes_info::nodes_info(self, r)))
            }
            ("GET", ["_nodes", node_id]) if route.api == "nodes.info" => {
                bind(r, &[("nodeId", node_id)]);
                ("nodes.info", Box::new(|r| crate::nodes_info::nodes_info(self, r)))
            }
            ("GET", ["_nodes", node_id, metrics]) if route.api == "nodes.info" => {
                bind(r, &[("nodeId", node_id), ("metrics", metrics)]);
                ("nodes.info", Box::new(|r| crate::nodes_info::nodes_info(self, r)))
            }
            ("GET", ["_cluster", "health"]) => ("cluster.health", Box::new(|r| crate::health::cluster_health(self, r))),
            ("GET" | "POST", ["_cluster", "allocation", "explain"]) => {
                ("cluster.allocation_explain", Box::new(|r| crate::allocation_explain::allocation_explain(self, r)))
            }
            ("POST", ["_cluster", "reroute"]) => ("cluster.reroute", Box::new(|r| crate::cluster_reroute::cluster_reroute(self, r))),
            // RestGetHealthAction
            ("GET", ["_health_report"]) => ("health_report", Box::new(|r| crate::health_report::health_report(self, r))),
            ("GET", ["_health_report", indicator]) => {
                bind(r, &[("indicator", indicator)]);
                ("health_report", Box::new(|r| crate::health_report::health_report(self, r)))
            }
            // the repository APIs (RestPutRepositoryAction and the others);
            // GET /_snapshot/_status is the snapshot status API
            ("PUT" | "POST", ["_snapshot", repository]) => {
                bind(r, &[("repository", repository)]);
                ("snapshot.create_repository", Box::new(|r| crate::repositories::put_repository(self, r)))
            }
            ("GET", ["_snapshot", "_status"]) => ("snapshot.status", Box::new(|r| crate::snapshot_status::snapshots_status_action(self, r))),
            ("GET", ["_snapshot", repository, "_status"]) => {
                bind(r, &[("repository", repository)]);
                ("snapshot.status", Box::new(|r| crate::snapshot_status::snapshots_status_action(self, r)))
            }
            ("GET", ["_snapshot", repository, snapshot, "_status"]) => {
                bind(r, &[("repository", repository), ("snapshot", snapshot)]);
                ("snapshot.status", Box::new(|r| crate::snapshot_status::snapshots_status_action(self, r)))
            }
            ("GET", ["_snapshot"]) => ("snapshot.get_repository", Box::new(|r| crate::repositories::get_repositories(self, r))),
            ("GET", ["_snapshot", repository]) if *repository != "_status" => {
                bind(r, &[("repository", repository)]);
                ("snapshot.get_repository", Box::new(|r| crate::repositories::get_repositories(self, r)))
            }
            // GET /_snapshot/{repository}/_status is the snapshot status API
            ("GET", ["_snapshot", repository, snapshot]) if *snapshot != "_status" => {
                bind(r, &[("repository", repository), ("snapshot", snapshot)]);
                ("snapshot.get", Box::new(|r| crate::snapshots::get_snapshots_action(self, r)))
            }
            ("DELETE", ["_snapshot", repository]) => {
                bind(r, &[("repository", repository)]);
                ("snapshot.delete_repository", Box::new(|r| crate::repositories::delete_repository(self, r)))
            }
            ("DELETE", ["_snapshot", repository, snapshot]) => {
                bind(r, &[("repository", repository), ("snapshot", snapshot)]);
                ("snapshot.delete", Box::new(|r| crate::repositories::delete_snapshots(self, r)))
            }
            ("POST", ["_snapshot", repository, "_verify"]) => {
                bind(r, &[("repository", repository)]);
                ("snapshot.verify_repository", Box::new(|r| crate::repositories::verify_repository_action(self, r)))
            }
            ("POST", ["_snapshot", repository, "_cleanup"]) => {
                bind(r, &[("repository", repository)]);
                ("snapshot.cleanup_repository", Box::new(|r| crate::repositories::cleanup_repository(self, r)))
            }
            ("PUT", ["_snapshot", repository, snapshot, "_clone", target_snapshot]) => {
                bind(r, &[("repository", repository), ("snapshot", snapshot), ("target_snapshot", target_snapshot)]);
                ("snapshot.clone", Box::new(|r| crate::snapshot_clone::clone_snapshot_action(self, r)))
            }
            ("POST", ["_snapshot", repository, snapshot, "_restore"]) => {
                bind(r, &[("repository", repository), ("snapshot", snapshot)]);
                ("snapshot.restore", Box::new(|r| crate::snapshot_restore::restore_snapshot_action(self, r)))
            }
            ("PUT" | "POST", ["_snapshot", repository, snapshot]) => {
                bind(r, &[("repository", repository), ("snapshot", snapshot)]);
                ("snapshot.create", Box::new(|r| crate::snapshot_create::create_snapshot_action(self, r)))
            }
            ("GET", ["_cluster", "pending_tasks"]) => {
                ("cluster.pending_tasks", Box::new(|r| crate::cat_cluster::pending_tasks(self, r)))
            }
            ("GET", ["_cluster", "health", index]) => {
                bind(r, &[("index", index)]);
                ("cluster.health", Box::new(|r| crate::health::cluster_health(self, r)))
            }
            ("PUT" | "POST", ["_bulk"]) => ("bulk", Box::new(|r| crate::documents::bulk(self, r))),
            ("PUT" | "POST", [index, "_bulk"]) => {
                bind(r, &[("index", index)]);
                ("bulk", Box::new(|r| crate::documents::bulk(self, r)))
            }
            ("GET" | "POST", ["_field_caps"]) => ("field_caps", Box::new(|r| crate::field_caps::field_caps(self, r))),
            ("GET" | "POST", [index, "_field_caps"]) => {
                bind(r, &[("index", index)]);
                ("field_caps", Box::new(|r| crate::field_caps::field_caps(self, r)))
            }
            ("GET" | "POST", ["_refresh"]) => ("indices.refresh", Box::new(|r| crate::admin::refresh_or_flush(self, r, false))),
            ("GET" | "POST", [index, "_refresh"]) => {
                bind(r, &[("index", index)]);
                ("indices.refresh", Box::new(|r| crate::admin::refresh_or_flush(self, r, false)))
            }
            ("POST", ["_cache", "clear"]) => ("indices.clear_cache", Box::new(|r| crate::admin::clear_cache(self, r))),
            ("POST", [index, "_cache", "clear"]) => {
                bind(r, &[("index", index)]);
                ("indices.clear_cache", Box::new(|r| crate::admin::clear_cache(self, r)))
            }
            ("POST", ["_forcemerge"]) => ("indices.forcemerge", Box::new(|r| crate::admin::force_merge(self, r))),
            ("POST", [index, "_forcemerge"]) => {
                bind(r, &[("index", index)]);
                ("indices.forcemerge", Box::new(|r| crate::admin::force_merge(self, r)))
            }
            ("GET" | "POST", ["_flush"]) => ("indices.flush", Box::new(|r| crate::admin::refresh_or_flush(self, r, true))),
            ("GET" | "POST", [index, "_flush"]) => {
                bind(r, &[("index", index)]);
                ("indices.flush", Box::new(|r| crate::admin::refresh_or_flush(self, r, true)))
            }
            // PathTrie: the literal segment before the index wildcard
            ("PUT", ["_settings"]) => ("indices.put_settings", Box::new(|r| crate::put_settings::put_settings(self, r))),
            ("PUT", [index]) => {
                bind(r, &[("index", index)]);
                ("indices.create", Box::new(|r| crate::admin::create_index(self, r)))
            }
            // RestCloseIndexAction, RestOpenIndexAction
            ("POST", ["_close"]) => ("indices.close", Box::new(|r| crate::close_open::close_index(self, r))),
            // RestRolloverIndexAction
            ("POST", [index, "_rollover"]) => {
                bind(r, &[("index", index)]);
                ("indices.rollover", Box::new(|r| crate::rollover::rollover(self, r)))
            }
            ("POST", [index, "_rollover", new_index]) => {
                bind(r, &[("index", index), ("new_index", new_index)]);
                ("indices.rollover", Box::new(|r| crate::rollover::rollover(self, r)))
            }
            // RestResizeHandler: RestShrinkIndexAction, RestSplitIndexAction, RestCloneIndexAction
            ("POST" | "PUT", [index, "_shrink", target]) => {
                bind(r, &[("index", index), ("target", target)]);
                ("indices.shrink", Box::new(|r| crate::resize::resize(self, r, ResizeType::Shrink)))
            }
            ("POST" | "PUT", [index, "_split", target]) => {
                bind(r, &[("index", index), ("target", target)]);
                ("indices.split", Box::new(|r| crate::resize::resize(self, r, ResizeType::Split)))
            }
            ("POST" | "PUT", [index, "_clone", target]) => {
                bind(r, &[("index", index), ("target", target)]);
                ("indices.clone", Box::new(|r| crate::resize::resize(self, r, ResizeType::Clone)))
            }
            ("POST", [index, "_close"]) => {
                bind(r, &[("index", index)]);
                ("indices.close", Box::new(|r| crate::close_open::close_index(self, r)))
            }
            ("POST", ["_open"]) => ("indices.open", Box::new(|r| crate::close_open::open_index(self, r))),
            ("POST", [index, "_open"]) => {
                bind(r, &[("index", index)]);
                ("indices.open", Box::new(|r| crate::close_open::open_index(self, r)))
            }
            // RestAddIndexBlockAction, RestRemoveIndexBlockAction
            ("PUT", [index, "_block", block]) => {
                bind(r, &[("index", index), ("block", block)]);
                ("indices.add_block", Box::new(|r| crate::index_block::add_index_block(self, r)))
            }
            ("DELETE", [index, "_block", block]) => {
                bind(r, &[("index", index), ("block", block)]);
                ("indices.remove_block", Box::new(|r| crate::index_block::remove_index_block(self, r)))
            }
            // RestClosePointInTimeAction (before an index's deletion)
            ("DELETE", ["_pit"]) => ("close_point_in_time", Box::new(|r| self.close_point_in_time(r))),
            ("DELETE", []) => ("indices.delete", Box::new(|r| crate::admin::delete_index(self, r))),
            ("DELETE", [index]) => {
                bind(r, &[("index", index)]);
                ("indices.delete", Box::new(|r| crate::admin::delete_index(self, r)))
            }
            ("PUT" | "POST", [index, "_doc", id]) => {
                bind(r, &[("index", index), ("id", id)]);
                ("index", Box::new(|r| crate::documents::index_document(self, r, IndexHandler::Index)))
            }
            ("PUT" | "POST", [index, "_create", id]) => {
                bind(r, &[("index", index), ("id", id)]);
                ("create", Box::new(|r| crate::documents::index_document(self, r, IndexHandler::Create)))
            }
            // RestUpdateAction
            ("POST", [index, "_update", id]) => {
                bind(r, &[("index", index), ("id", id)]);
                ("update", Box::new(|r| crate::update::update_document(self, r)))
            }
            ("POST", [index, slice, "_update", id]) => {
                bind(r, &[("index", index), ("_slice", slice), ("id", id)]);
                ("update", Box::new(|r| crate::update::update_document(self, r)))
            }
            ("POST", [index, "_doc"]) => {
                bind(r, &[("index", index)]);
                ("index", Box::new(|r| crate::documents::index_document(self, r, IndexHandler::AutoId)))
            }
            ("PUT" | "POST", [index, slice, "_doc", id]) => {
                bind(r, &[("index", index), ("_slice", slice), ("id", id)]);
                ("index", Box::new(|r| crate::documents::index_document(self, r, IndexHandler::Index)))
            }
            ("PUT" | "POST", [index, slice, "_create", id]) => {
                bind(r, &[("index", index), ("_slice", slice), ("id", id)]);
                ("create", Box::new(|r| crate::documents::index_document(self, r, IndexHandler::Create)))
            }
            ("POST", [index, slice, "_doc"]) => {
                bind(r, &[("index", index), ("_slice", slice)]);
                ("index", Box::new(|r| crate::documents::index_document(self, r, IndexHandler::AutoId)))
            }
            ("GET" | "HEAD", [index, "_doc", id]) => {
                bind(r, &[("index", index), ("id", id)]);
                (if head { "exists" } else { "get" }, Box::new(move |r| crate::documents::get_document(self, r, head)))
            }
            ("GET" | "HEAD", [index, slice, "_doc", id]) => {
                bind(r, &[("index", index), ("_slice", slice), ("id", id)]);
                (if head { "exists" } else { "get" }, Box::new(move |r| crate::documents::get_document(self, r, head)))
            }
            // RestGetSourceAction
            ("GET" | "HEAD", [index, "_source", id]) if matches!(route.api, "get_source" | "exists_source") => {
                bind(r, &[("index", index), ("id", id)]);
                (route.api, Box::new(move |r| crate::documents::get_source(self, r, head)))
            }
            // RestMultiGetAction
            ("GET" | "POST", ["_mget"]) if route.api == "mget" => ("mget", Box::new(|r| crate::multi_get::multi_get(self, r))),
            ("GET" | "POST", [index, "_mget"]) if route.api == "mget" => {
                bind(r, &[("index", index)]);
                ("mget", Box::new(|r| crate::multi_get::multi_get(self, r)))
            }
            ("GET" | "POST", [index, slice, "_mget"]) if route.api == "mget" => {
                bind(r, &[("index", index), ("_slice", slice)]);
                ("mget", Box::new(|r| crate::multi_get::multi_get(self, r)))
            }
            // RestDeleteByQueryAction
            ("POST", [index, "_delete_by_query"]) if route.api == "delete_by_query" => {
                bind(r, &[("index", index)]);
                ("delete_by_query", Box::new(|r| crate::bulk_by_query::delete_by_query(self, r)))
            }
            ("POST", [index, slice, "_delete_by_query"]) if route.api == "delete_by_query" => {
                bind(r, &[("index", index), ("_slice", slice)]);
                ("delete_by_query", Box::new(|r| crate::bulk_by_query::delete_by_query(self, r)))
            }
            // RestUpdateByQueryAction
            ("POST", [index, "_update_by_query"]) if route.api == "update_by_query" => {
                bind(r, &[("index", index)]);
                ("update_by_query", Box::new(|r| crate::bulk_by_query::update_by_query(self, r)))
            }
            ("POST", [index, slice, "_update_by_query"]) if route.api == "update_by_query" => {
                bind(r, &[("index", index), ("_slice", slice)]);
                ("update_by_query", Box::new(|r| crate::bulk_by_query::update_by_query(self, r)))
            }
            // RestReindexAction
            ("POST", ["_reindex"]) if route.api == "reindex" => ("reindex", Box::new(|r| crate::reindex::reindex(self, r))),
            // RestListReindexAction, RestGetReindexAction, RestCancelReindexAction
            ("GET", ["_reindex"]) if route.api == "reindex_list" => {
                ("reindex_list", Box::new(|r| crate::reindex_management::list_reindex(self, r)))
            }
            ("GET", ["_reindex", task_id]) if route.api == "reindex_get" => {
                bind(r, &[("task_id", task_id)]);
                ("reindex_get", Box::new(|r| crate::reindex_management::get_reindex(self, r)))
            }
            ("POST", ["_reindex", task_id, "_cancel"]) if route.api == "reindex_cancel" => {
                bind(r, &[("task_id", task_id)]);
                ("reindex_cancel", Box::new(|r| crate::reindex_management::cancel_reindex(self, r)))
            }
            // RestReindexRethrottleAction, RestUpdateAndDeleteByQueryRethrottleAction
            ("POST", ["_reindex", task_id, "_rethrottle"]) if route.api == "reindex_rethrottle" => {
                bind(r, &[("task_id", task_id)]);
                ("reindex_rethrottle", Box::new(|r| crate::rethrottle::reindex_rethrottle(self, r)))
            }
            ("POST", ["_update_by_query", task_id, "_rethrottle"]) if route.api == "update_by_query_rethrottle" => {
                bind(r, &[("task_id", task_id)]);
                ("update_by_query_rethrottle", Box::new(|r| crate::rethrottle::update_and_delete_by_query_rethrottle(self, r)))
            }
            ("POST", ["_delete_by_query", task_id, "_rethrottle"]) if route.api == "delete_by_query_rethrottle" => {
                bind(r, &[("task_id", task_id)]);
                ("delete_by_query_rethrottle", Box::new(|r| crate::rethrottle::update_and_delete_by_query_rethrottle(self, r)))
            }
            // RestTermVectorsAction, RestMultiTermVectorsAction
            ("GET" | "POST", [index, "_termvectors"]) if route.api == "termvectors" => {
                bind(r, &[("index", index)]);
                ("termvectors", Box::new(|r| crate::term_vectors::term_vectors(self, r)))
            }
            ("GET" | "POST", [index, "_termvectors", id]) if route.api == "termvectors" => {
                bind(r, &[("index", index), ("id", id)]);
                ("termvectors", Box::new(|r| crate::term_vectors::term_vectors(self, r)))
            }
            ("GET" | "POST", [index, slice, "_termvectors"]) if route.api == "termvectors" => {
                bind(r, &[("index", index), ("_slice", slice)]);
                ("termvectors", Box::new(|r| crate::term_vectors::term_vectors(self, r)))
            }
            ("GET" | "POST", [index, slice, "_termvectors", id]) if route.api == "termvectors" => {
                bind(r, &[("index", index), ("_slice", slice), ("id", id)]);
                ("termvectors", Box::new(|r| crate::term_vectors::term_vectors(self, r)))
            }
            ("GET" | "POST", ["_mtermvectors"]) if route.api == "mtermvectors" => {
                ("mtermvectors", Box::new(|r| crate::term_vectors::multi_term_vectors(self, r)))
            }
            ("GET" | "POST", [index, "_mtermvectors"]) if route.api == "mtermvectors" => {
                bind(r, &[("index", index)]);
                ("mtermvectors", Box::new(|r| crate::term_vectors::multi_term_vectors(self, r)))
            }
            ("GET" | "POST", [index, slice, "_mtermvectors"]) if route.api == "mtermvectors" => {
                bind(r, &[("index", index), ("_slice", slice)]);
                ("mtermvectors", Box::new(|r| crate::term_vectors::multi_term_vectors(self, r)))
            }
            ("DELETE", [index, "_doc", id]) => {
                bind(r, &[("index", index), ("id", id)]);
                ("delete", Box::new(|r| crate::documents::delete_document(self, r)))
            }
            ("DELETE", [index, slice, "_doc", id]) => {
                bind(r, &[("index", index), ("_slice", slice), ("id", id)]);
                ("delete", Box::new(|r| crate::documents::delete_document(self, r)))
            }
            ("GET" | "POST", ["_search", "scroll"]) if route.api == "scroll" => ("scroll", Box::new(|r| self.search_scroll(r))),
            ("GET" | "POST", ["_search", "scroll", id]) if route.api == "scroll" => {
                bind(r, &[("scroll_id", id)]);
                ("scroll", Box::new(|r| self.search_scroll(r)))
            }
            ("DELETE", ["_search", "scroll"]) if route.api == "clear_scroll" => {
                ("clear_scroll", Box::new(|r| self.clear_scroll(r)))
            }
            ("DELETE", ["_search", "scroll", id]) if route.api == "clear_scroll" => {
                bind(r, &[("scroll_id", id)]);
                ("clear_scroll", Box::new(|r| self.clear_scroll(r)))
            }
            ("GET" | "POST", ["_search", "template"]) => ("search_template", Box::new(|r| self.search_template(r))),
            ("GET" | "POST", [index, "_search", "template"]) => {
                bind(r, &[("index", index)]);
                ("search_template", Box::new(|r| self.search_template(r)))
            }
            ("GET" | "POST", [index, slice, "_search", "template"]) => {
                bind(r, &[("index", index), ("_slice", slice)]);
                ("search_template", Box::new(|r| self.search_template(r)))
            }
            ("GET" | "POST", ["_render", "template"]) => ("render_search_template", Box::new(|r| self.render_search_template(r))),
            ("GET" | "POST", ["_render", "template", id]) => {
                bind(r, &[("id", id)]);
                ("render_search_template", Box::new(|r| self.render_search_template(r)))
            }
            ("GET" | "POST", ["_msearch", "template"]) => ("msearch_template", Box::new(|r| self.msearch_template(r))),
            ("GET" | "POST", [index, "_msearch", "template"]) => {
                bind(r, &[("index", index)]);
                ("msearch_template", Box::new(|r| self.msearch_template(r)))
            }
            ("GET" | "POST", ["_search"]) => ("search", Box::new(|r| self.search_or_count(r, true))),
            ("GET" | "POST", [index, "_search"]) => {
                bind(r, &[("index", index)]);
                ("search", Box::new(|r| self.search_or_count(r, true)))
            }
            ("GET" | "POST", [index, slice, "_search"]) => {
                bind(r, &[("index", index), ("_slice", slice)]);
                ("search", Box::new(|r| self.search_or_count(r, true)))
            }
            // RestSetLogStreamsEnabledAction, RestStreamsStatusAction
            ("POST", ["_streams", name, "_enable"]) => {
                bind(r, &[("name", name)]);
                ("streams.logs_enable", Box::new(|r| crate::streams::set_enabled(self, r, true)))
            }
            ("POST", ["_streams", name, "_disable"]) => {
                bind(r, &[("name", name)]);
                ("streams.logs_disable", Box::new(|r| crate::streams::set_enabled(self, r, false)))
            }
            ("GET", ["_streams", "status"]) => ("streams.status", Box::new(|r| crate::streams::status(self, r))),
            ("GET" | "POST", ["_rank_eval"]) => ("rank_eval", Box::new(|r| self.rank_eval(r))),
            ("GET" | "POST", [index, "_rank_eval"]) => {
                bind(r, &[("index", index)]);
                ("rank_eval", Box::new(|r| self.rank_eval(r)))
            }
            ("GET" | "POST", ["_msearch"]) => ("msearch", Box::new(|r| self.msearch(r))),
            ("GET" | "POST", [index, "_msearch"]) => {
                bind(r, &[("index", index)]);
                ("msearch", Box::new(|r| self.msearch(r)))
            }
            ("POST", ["_pit"]) => ("open_point_in_time", Box::new(|r| self.open_point_in_time(r))),
            ("POST", [index, "_pit"]) => {
                bind(r, &[("index", index)]);
                ("open_point_in_time", Box::new(|r| self.open_point_in_time(r)))
            }
            ("GET" | "POST", [index, "_explain", id]) => {
                bind(r, &[("index", index), ("id", id)]);
                ("explain", Box::new(|r| self.run_explain(r)))
            }
            ("GET" | "POST", [index, slice, "_explain", id]) => {
                bind(r, &[("index", index), ("_slice", slice), ("id", id)]);
                ("explain", Box::new(|r| self.run_explain(r)))
            }
            ("GET" | "POST", ["_validate", "query"]) => ("indices.validate_query", Box::new(|r| self.validate_query(r))),
            ("GET" | "POST", [index, "_validate", "query"]) => {
                bind(r, &[("index", index)]);
                ("indices.validate_query", Box::new(|r| self.validate_query(r)))
            }
            ("GET" | "POST", [index, "_knn_search"]) => {
                bind(r, &[("index", index)]);
                ("knn_search", Box::new(|r| self.knn_search(r)))
            }
            ("GET", ["_shard_stores"]) => ("indices.shard_stores", Box::new(|r| crate::shard_stores::shard_stores(self, r))),
            ("GET", [index, "_shard_stores"]) => {
                bind(r, &[("index", index)]);
                ("indices.shard_stores", Box::new(|r| crate::shard_stores::shard_stores(self, r)))
            }
            ("POST", ["_internal", "prevalidate_node_removal"]) => (
                "_internal.prevalidate_node_removal",
                Box::new(|r| crate::prevalidate_node_removal::prevalidate_node_removal(self, r)),
            ),
            ("GET" | "POST", ["_search_shards"]) => ("search_shards", Box::new(|r| crate::search_shards::search_shards(self, r))),
            ("GET" | "POST", [index, "_search_shards"]) => {
                bind(r, &[("index", index)]);
                ("search_shards", Box::new(|r| crate::search_shards::search_shards(self, r)))
            }
            ("GET" | "POST", ["_count"]) => ("count", Box::new(|r| self.search_or_count(r, false))),
            ("GET" | "POST", [index, "_count"]) => {
                bind(r, &[("index", index)]);
                ("count", Box::new(|r| self.search_or_count(r, false)))
            }
            ("GET" | "POST", [index, slice, "_count"]) => {
                bind(r, &[("index", index), ("_slice", slice)]);
                ("count", Box::new(|r| self.search_or_count(r, false)))
            }
            ("GET", ["_mapping" | "_mappings"]) => ("indices.get_mapping", Box::new(|r| crate::get_index::get_mapping(self, r))),
            ("GET", [index, "_mapping" | "_mappings"]) => {
                bind(r, &[("index", index)]);
                ("indices.get_mapping", Box::new(|r| crate::get_index::get_mapping(self, r)))
            }
            // RestGetFieldMappingAction
            ("GET", ["_mapping", "field", fields]) => {
                bind(r, &[("fields", fields)]);
                ("indices.get_field_mapping", Box::new(|r| crate::get_field_mapping::get_field_mapping(self, r)))
            }
            ("GET", [index, "_mapping", "field", fields]) => {
                bind(r, &[("index", index), ("fields", fields)]);
                ("indices.get_field_mapping", Box::new(|r| crate::get_field_mapping::get_field_mapping(self, r)))
            }
            // RestReloadAnalyzersAction
            ("GET" | "POST", [index, "_reload_search_analyzers"]) => {
                bind(r, &[("index", index)]);
                ("indices.reload_search_analyzers", Box::new(|r| crate::synonyms::reload_search_analyzers(self, r)))
            }
            // RestAnalyzeAction
            ("GET" | "POST", ["_analyze"]) => ("indices.analyze", Box::new(|r| crate::analyze::analyze(self, r))),
            ("GET" | "POST", [index, "_analyze"]) => {
                bind(r, &[("index", index)]);
                ("indices.analyze", Box::new(|r| crate::analyze::analyze(self, r)))
            }
            // RestPutMappingAction
            ("PUT" | "POST", [index, "_mapping" | "_mappings"]) => {
                bind(r, &[("index", index)]);
                ("indices.put_mapping", Box::new(|r| crate::put_mapping::put_mapping(self, r)))
            }
            ("PUT", [index, "_settings"]) => {
                bind(r, &[("index", index)]);
                ("indices.put_settings", Box::new(|r| crate::put_settings::put_settings(self, r)))
            }
            ("GET", ["_settings"]) => ("indices.get_settings", Box::new(|r| crate::get_index::get_settings(self, r))),
            // PathTrie tries a wildcard first segment before a wildcard
            // last one: /_settings/_settings is index "_settings"
            ("GET", [index, "_settings"]) => {
                bind(r, &[("index", index)]);
                ("indices.get_settings", Box::new(|r| crate::get_index::get_settings(self, r)))
            }
            ("GET", ["_settings", name]) => {
                bind(r, &[("name", name)]);
                ("indices.get_settings", Box::new(|r| crate::get_index::get_settings(self, r)))
            }
            ("GET", [index, "_settings" | "_setting", name]) => {
                bind(r, &[("index", index), ("name", name)]);
                ("indices.get_settings", Box::new(|r| crate::get_index::get_settings(self, r)))
            }
            ("GET", ["_cat"]) => ("cat.help", Box::new(crate::cat::cat_listing)),
            ("GET", ["_cat", "aliases"]) => ("cat.aliases", Box::new(|r| crate::cat_actions::aliases(self, r))),
            ("GET", ["_cat", "aliases", alias]) => {
                bind(r, &[("alias", alias)]);
                ("cat.aliases", Box::new(|r| crate::cat_actions::aliases(self, r)))
            }
            ("GET" | "POST", ["_cat", "count"]) => ("cat.count", Box::new(|r| crate::cat_actions::count(self, r))),
            ("GET" | "POST", ["_cat", "count", index]) => {
                bind(r, &[("index", index)]);
                ("cat.count", Box::new(|r| crate::cat_actions::count(self, r)))
            }
            ("GET", ["_cat", "indices"]) => ("cat.indices", Box::new(|r| crate::cat_indices::cat_indices(self, r))),
            ("GET", ["_cat", "indices", index]) => {
                bind(r, &[("index", index)]);
                ("cat.indices", Box::new(|r| crate::cat_indices::cat_indices(self, r)))
            }
            ("GET", ["_cat", "shards"]) => ("cat.shards", Box::new(|r| crate::cat_shards::cat_shards(self, r))),
            ("GET", ["_cat", "shards", index]) => {
                bind(r, &[("index", index)]);
                ("cat.shards", Box::new(|r| crate::cat_shards::cat_shards(self, r)))
            }
            ("GET", ["_cat", "segments"]) => ("cat.segments", Box::new(|r| crate::cat_segments::cat_segments(self, r))),
            ("GET", ["_cat", "segments", index]) => {
                bind(r, &[("index", index)]);
                ("cat.segments", Box::new(|r| crate::cat_segments::cat_segments(self, r)))
            }
            ("GET", ["_cat", "health"]) => ("cat.health", Box::new(|r| crate::cat_actions::health(self, r))),
            ("GET", ["_cat", "fielddata"]) => ("cat.fielddata", Box::new(|r| crate::cat_actions::fielddata(self, r))),
            ("GET", ["_cat", "fielddata", fields]) => {
                bind(r, &[("fields", fields)]);
                ("cat.fielddata", Box::new(|r| crate::cat_actions::fielddata(self, r)))
            }
            ("GET", ["_cat", "recovery"]) => ("cat.recovery", Box::new(|r| crate::recovery::cat_recovery(self, r))),
            ("GET", ["_cat", "recovery", index]) => {
                bind(r, &[("index", index)]);
                ("cat.recovery", Box::new(|r| crate::recovery::cat_recovery(self, r)))
            }
            // RestListTasksAction, RestGetTaskAction, RestCancelTasksAction,
            // RestTasksAction
            ("GET", ["_tasks"]) => ("tasks.list", Box::new(|r| crate::tasks_api::list_tasks(self, r))),
            ("POST", ["_tasks", "_cancel"]) => ("tasks.cancel", Box::new(|r| crate::tasks_api::cancel_tasks(self, r))),
            ("POST", ["_tasks", task_id, "_cancel"]) => {
                bind(r, &[("task_id", task_id)]);
                ("tasks.cancel", Box::new(|r| crate::tasks_api::cancel_tasks(self, r)))
            }
            ("GET", ["_tasks", task_id]) => {
                bind(r, &[("task_id", task_id)]);
                ("tasks.get", Box::new(|r| crate::tasks_api::get_task(self, r)))
            }
            ("GET", ["_cat", "tasks"]) => ("cat.tasks", Box::new(|r| crate::tasks_api::cat_tasks(self, r))),
            // RestClusterInfoAction
            ("GET", ["_info", target]) if route.api == "cluster.info" => {
                bind(r, &[("target", target)]);
                ("cluster.info", Box::new(|r| crate::cluster_info::cluster_info(self, r)))
            }
            ("GET", ["_cat", "circuit_breaker"]) => {
                ("cat.circuit_breaker", Box::new(|r| crate::cat_circuit_breaker::cat_circuit_breaker(self, r)))
            }
            ("GET", ["_cat", "circuit_breaker", patterns]) => {
                bind(r, &[("circuit_breaker_patterns", patterns)]);
                ("cat.circuit_breaker", Box::new(|r| crate::cat_circuit_breaker::cat_circuit_breaker(self, r)))
            }
            ("GET", ["_cat", "thread_pool"]) => {
                ("cat.thread_pool", Box::new(|r| crate::cat_thread_pool::cat_thread_pool(self, r)))
            }
            ("GET", ["_cat", "thread_pool", patterns]) => {
                bind(r, &[("thread_pool_patterns", patterns)]);
                ("cat.thread_pool", Box::new(|r| crate::cat_thread_pool::cat_thread_pool(self, r)))
            }
            ("GET", ["_cat", "nodes"]) => ("cat.nodes", Box::new(|r| crate::cat_nodes::cat_nodes(self, r))),
            ("GET", ["_cat", "master"]) => ("cat.master", Box::new(|r| crate::cat_cluster::master(self, r))),
            ("GET", ["_cat", "allocation"]) => {
                ("cat.allocation", Box::new(|r| crate::cat_allocation::cat_allocation(self, r)))
            }
            ("GET", ["_cat", "allocation", nodes]) => {
                bind(r, &[("nodes", nodes)]);
                ("cat.allocation", Box::new(|r| crate::cat_allocation::cat_allocation(self, r)))
            }
            ("GET", ["_cat", "nodeattrs"]) => ("cat.nodeattrs", Box::new(|r| crate::cat_cluster::nodeattrs(self, r))),
            ("GET", ["_cat", "plugins"]) => ("cat.plugins", Box::new(|r| crate::cat_cluster::plugins(self, r))),
            ("GET", ["_cat", "pending_tasks"]) => {
                ("cat.pending_tasks", Box::new(|r| crate::cat_cluster::cat_pending_tasks(self, r)))
            }
            ("GET", ["_cat", "repositories"]) => {
                ("cat.repositories", Box::new(|r| crate::cat_cluster::repositories(self, r)))
            }
            ("GET", ["_cat", "snapshots"]) => ("cat.snapshots", Box::new(|r| crate::cat_cluster::snapshots(self, r))),
            ("GET", ["_cat", "snapshots", repository]) => {
                bind(r, &[("repository", repository)]);
                ("cat.snapshots", Box::new(|r| crate::cat_cluster::snapshots(self, r)))
            }
            ("GET", ["_cat", "templates"]) => ("cat.templates", Box::new(|r| crate::cat_actions::templates(self, r))),
            ("GET", ["_cat", "templates", name]) => {
                bind(r, &[("name", name)]);
                ("cat.templates", Box::new(|r| crate::cat_actions::templates(self, r)))
            }
            ("GET", ["_cat", "component_templates"]) => {
                ("cat.component_templates", Box::new(|r| crate::cat_actions::component_templates(self, r)))
            }
            ("GET", ["_cat", "component_templates", name]) => {
                bind(r, &[("name", name)]);
                ("cat.component_templates", Box::new(|r| crate::cat_actions::component_templates(self, r)))
            }
            ("GET", ["_segments"]) => ("indices.segments", Box::new(|r| crate::indices_segments::indices_segments(self, r))),
            ("GET", [index, "_field_usage_stats"]) => {
                bind(r, &[("index", index)]);
                ("indices.field_usage_stats", Box::new(|r| crate::field_usage::field_usage_stats(self, r)))
            }
            ("GET", [index, "_segments"]) => {
                bind(r, &[("index", index)]);
                ("indices.segments", Box::new(|r| crate::indices_segments::indices_segments(self, r)))
            }
            ("GET", ["_recovery"]) => ("indices.recovery", Box::new(|r| crate::recovery::recovery(self, r))),
            ("GET", [index, "_recovery"]) => {
                bind(r, &[("index", index)]);
                ("indices.recovery", Box::new(|r| crate::recovery::recovery(self, r)))
            }
            ("GET", ["_stats"]) => ("indices.stats", Box::new(|r| crate::indices_stats::indices_stats(self, r))),
            ("GET", ["_stats", metric]) => {
                bind(r, &[("metric", metric)]);
                ("indices.stats", Box::new(|r| crate::indices_stats::indices_stats(self, r)))
            }
            ("GET", [index, "_stats"]) => {
                bind(r, &[("index", index)]);
                ("indices.stats", Box::new(|r| crate::indices_stats::indices_stats(self, r)))
            }
            ("GET", [index, "_stats", metric]) => {
                bind(r, &[("index", index), ("metric", metric)]);
                ("indices.stats", Box::new(|r| crate::indices_stats::indices_stats(self, r)))
            }
            ("GET" | "HEAD", [index]) => {
                bind(r, &[("index", index)]);
                (if head { "indices.exists" } else { "indices.get" }, Box::new(|r| crate::get_index::get_index(self, r)))
            }
            _ => ("", Box::new(|_| Err(route_not_supported(route)))),
        };
        // the router decides which API the request reaches; a handler of
        // cz's for another API at a look-alike path does not run
        if api != route.api {
            return Err(route_not_supported(route));
        }
        if probe {
            return Ok(Response::json(200, String::new()));
        }
        let r: &RestRequest = r;
        // RestController.dispatchRequest: a body needs a Content-Type the
        // handler takes (RestHandler.mediaTypesValid: an XContent type;
        // RestBulkAction, RestMultiSearchAction: one with a bulk
        // separator); browser-safelisted
        // types are refused as a CSRF safeguard (no handler cz serves opts
        // in to form-encoded bodies)
        if r.has_content() {
            let safelisted = r
                .media
                .content_type
                .as_ref()
                .is_some_and(|p| SAFELISTED_MEDIA_TYPES.contains(&p.media_type_without_parameters().as_str()));
            let delimited = api == "bulk" || api == "msearch";
            let valid = r.media.xcontent_type.is_some_and(|t| !delimited || t.supports_delimited_bulk_requests());
            if safelisted || !valid {
                return Ok(content_type_not_supported(r));
            }
            if let Some(t) = r.media.xcontent_type.filter(|t| t.canonical() != XContentType::Json) {
                return Err(EsException::not_supported(format!("{} request bodies are not supported yet", t.name())));
            }
        }
        // REST API version 8: the current handlers serve it
        // (MethodHandlers.getHandler), with the differences each keeps for
        // it; cluster reroute's (the cluster state in its response) is not
        // served
        if r.media.rest_api_version == Some(8) && api == "cluster.reroute" {
            return Err(EsException::not_supported("REST API compatibility with version 8 for [cluster.reroute] is not supported yet"));
        }
        let _version = crate::media_type::RestApiVersionScope::enter(r.media.rest_api_version);
        // the stored scripts the request's scripts name, read as it is parsed
        let _scripts = crate::script::StoredScriptsScope::enter(self.indices.clone());
        // RestController.dispatchRequest: the body is reserved on the
        // in-flight requests breaker until the response is sent
        // (ResourceHandlingHttpChannel); a handler that cannot trip the
        // breaker counts it whatever the limit
        let _in_flight = InFlight::reserve(r.content_length(), can_trip_circuit_breaker(api))?;
        // the response channel that keeps the route's statistics
        // (ResourceHandlingHttpChannel) exists from here on
        *route_start = Some(crate::http_stats::RouteStart::now(route.path, r.content_length()));
        r.read_channel_params()?;
        // TransportAction.execute: the action runs as a task of the node,
        // the current task of this thread while it runs
        let registered = match crate::task_actions::rest_action(api) {
            Some((action, cancellable)) => Some(self.tasks.register(crate::tasks::NewTask {
                kind: "transport",
                action,
                description: String::new(),
                parent: crate::tasks::TaskId::empty(),
                headers: crate::tasks::task_headers(&r.headers)?,
                cancellable,
            })),
            None => None,
        };
        let _current = crate::tasks::enter(registered.as_ref().map(|g| g.task.clone()));
        // the work is counted under the pool Elasticsearch runs it on
        let _work = crate::thread_pool::rest_pool(api).and_then(|pool| self.thread_pools.run_on(pool));
        crate::resolver::set_handler_system_access(crate::resolver::allows_system_index_access_by_default(api));
        handler(r)
    }
}

#[cfg(test)]
mod tests {
    use super::http_date;

    #[test]
    fn http_date_matches_the_rfc_1123_layout() {
        assert_eq!(http_date(0), "Thu, 01 Jan 1970 00:00:00 GMT");
        assert_eq!(http_date(951_782_400), "Tue, 29 Feb 2000 00:00:00 GMT");
        assert_eq!(http_date(1_798_115_817), "Thu, 24 Dec 2026 12:36:57 GMT");
        assert_eq!(http_date(-1), "Wed, 31 Dec 1969 23:59:59 GMT");
    }
}
