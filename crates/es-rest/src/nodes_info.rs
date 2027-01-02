// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/cluster/RestNodesInfoAction.java (prepareRequest)
//   action/admin/cluster/node/info/NodesInfoMetrics.java (Metric)
//   action/admin/cluster/node/info/NodesInfoResponse.java (toXContent)
//   rest/action/RestActions.java (buildNodesHeader)
//   cluster/node/DiscoveryNodes.java (resolveNodes)
//   monitor/os/OsInfo.java, monitor/os/OsProbe.java (getPrettyName)
//   monitor/process/ProcessInfo.java, http/HttpInfo.java, ingest/IngestInfo.java
//   search/aggregations/support/AggregationInfo.java, ValuesSourceRegistry.java,
//   CoreValuesSourceType.java, TimeSeriesValuesSourceType.java; search/SearchModule.java
//   common/xcontent XContentBuilder.humanReadableField (TimeValue, ByteSizeValue)
//   plugins/PluginDescriptor.java (toXContent),
//   action/admin/cluster/node/info/PluginsAndModules.java (getModuleInfos)
// and modules/{aggregations,analysis-common,bitmap,data-streams,dot-prefix-validation,
//   health-shards-availability,ingest-common,ingest-otel,lang-expression,lang-mustache,lang-painless,
//   mapper-extras,parent-join,percolator,rank-eval,reindex,reindex-management,rest-root,
//   runtime-fields-common,streams,transport-netty4,user-agent}/build.gradle (the esplugin descriptions and classnames)
//
// `GET /_nodes[/{node_id}][/{metric}]`: the one node of this cluster.
// The sections describe this node, not a JVM's:
// - os: what the JDK reports for the host (os.name, os.arch, os.version as
//   System.getProperty gives them on the same machine) and its processors;
// - process: this process's id; memory is never locked;
// - http: the address it serves and Elasticsearch's default maximum
//   content length, which the HTTP layer enforces;
// - plugins: those the node loaded (crate::plugins); modules: those of the default distribution whose
//   features this node serves, in part, with their descriptors (the
//   modules' build files); ingest: the processors it runs;
// - aggregations: the aggregations it serves and their value types.
// - thread_pool: the pools as Elasticsearch sizes them for the node's
//   processors (crate::thread_pool; DIVERGENCES D-0069).
// - transport: the transport layer's addresses (crate::network).
// - jvm: this process's own figures in place of a JVM's (local_jvm_info).
// - total_indexing_buffer (the indices metric): the indexing memory
//   controller's buffer (es_index::indexing_memory).

use es_index::errors::EsException;

use crate::action::Node;
use crate::http::Response;
use crate::json::string;
use crate::local_node::LocalNode;
use crate::rest::{parse_boolean, RestRequest};
use crate::settings_xcontent::to_xcontent;
use es_index::stats::XContentBuilder;

/// A module's PluginDescriptor (its plugin-descriptor.properties, from
/// the module's build file).
struct Module {
    name: &'static str,
    description: &'static str,
    classname: &'static str,
    extended_plugins: &'static [&'static str],
}

/// The java.version of the modules' descriptors.
const MODULE_JAVA_VERSION: &str = "21";

/// The names of the node's modules (the plugins may extend them).
pub fn module_names() -> Vec<&'static str> {
    MODULES.iter().map(|m| m.name).collect()
}

/// The modules of the default distribution whose features this node
/// serves, in part (FEATURE_MATRIX), by name.
const MODULES: [Module; 22] = [
    Module {
        name: "aggregations",
        description: "Adds \"built in\" aggregations to Elasticsearch.",
        classname: "org.elasticsearch.aggregations.AggregationsPlugin",
        extended_plugins: &["lang-painless"],
    },
    Module {
        name: "analysis-common",
        description: "Adds \"built in\" analyzers to Elasticsearch.",
        classname: "org.elasticsearch.analysis.common.CommonAnalysisPlugin",
        extended_plugins: &["lang-painless"],
    },
    Module {
        name: "bitmap",
        description: "Adds bitmap_terms query for efficient integer and long set matching using RoaringBitmap",
        classname: "org.elasticsearch.index.query.bitmapterms.BitmapPlugin",
        extended_plugins: &[],
    },
    Module {
        name: "data-streams",
        description: "Elasticsearch Expanded Pack Plugin - Data Streams",
        classname: "org.elasticsearch.datastreams.DataStreamsPlugin",
        extended_plugins: &[],
    },
    Module {
        name: "dot-prefix-validation",
        description: "Validation for dot-prefixed indices for non-operator users",
        classname: "org.elasticsearch.validation.DotPrefixValidationPlugin",
        extended_plugins: &[],
    },
    Module {
        name: "health-shards-availability",
        description: "Health report API extension providing the shards_availability output",
        classname: "org.elasticsearch.health.plugin.ShardsAvailabilityPlugin",
        extended_plugins: &[],
    },
    Module {
        name: "ingest-common",
        description: "Module for ingest processors that do not require additional security permissions or have large dependencies and resources",
        classname: "org.elasticsearch.ingest.common.IngestCommonPlugin",
        extended_plugins: &["lang-painless"],
    },
    Module {
        name: "ingest-otel",
        description: "Ingest processor that normalizes ECS documents to OpenTelemetry-compatible namespaces",
        classname: "org.elasticsearch.ingest.otel.NormalizeForStreamPlugin",
        extended_plugins: &["ingest-common"],
    },
    Module {
        name: "lang-expression",
        description: "Lucene expressions integration for Elasticsearch",
        classname: "org.elasticsearch.script.expression.ExpressionPlugin",
        extended_plugins: &[],
    },
    Module {
        name: "lang-mustache",
        description: "Mustache scripting integration for Elasticsearch",
        classname: "org.elasticsearch.script.mustache.MustachePlugin",
        extended_plugins: &[],
    },
    Module {
        name: "lang-painless",
        description: "An easy, safe and fast scripting language for Elasticsearch",
        classname: "org.elasticsearch.painless.PainlessPlugin",
        extended_plugins: &[],
    },
    Module {
        name: "mapper-extras",
        description: "Adds advanced field mappers",
        classname: "org.elasticsearch.index.mapper.extras.MapperExtrasPlugin",
        extended_plugins: &[],
    },
    Module {
        name: "parent-join",
        description: "This module adds the support parent-child queries and aggregations",
        classname: "org.elasticsearch.join.ParentJoinPlugin",
        extended_plugins: &[],
    },
    Module {
        name: "percolator",
        description: "Percolator module adds capability to index queries and query these queries by specifying documents",
        classname: "org.elasticsearch.percolator.PercolatorPlugin",
        extended_plugins: &[],
    },
    Module {
        name: "rank-eval",
        description: "The Rank Eval module adds APIs to evaluate ranking quality.",
        classname: "org.elasticsearch.index.rankeval.RankEvalPlugin",
        extended_plugins: &[],
    },
    Module {
        name: "reindex",
        description: "The Reindex module adds APIs to reindex from one index to another or update documents in place.",
        classname: "org.elasticsearch.reindex.ReindexPlugin",
        extended_plugins: &[],
    },
    Module {
        name: "reindex-management",
        description: "Reindex management features and endpoints",
        classname: "org.elasticsearch.reindex.management.ReindexManagementPlugin",
        extended_plugins: &["reindex"],
    },
    Module {
        name: "rest-root",
        description: "Adds HEAD and GET / endpoint to Elasticsearch",
        classname: "org.elasticsearch.rest.root.MainRestPlugin",
        extended_plugins: &[],
    },
    Module {
        name: "runtime-fields-common",
        description: "Module for runtime fields features and extensions that have large dependencies",
        classname: "org.elasticsearch.runtimefields.RuntimeFieldsCommonPlugin",
        extended_plugins: &["lang-painless"],
    },
    Module {
        name: "streams",
        description: "The module adds support for the wired streams functionality including logs ingest",
        classname: "org.elasticsearch.rest.streams.StreamsPlugin",
        extended_plugins: &[],
    },
    Module {
        name: "transport-netty4",
        description: "Netty 4 based transport implementation",
        classname: "org.elasticsearch.transport.netty4.Netty4Plugin",
        extended_plugins: &[],
    },
    Module {
        name: "user-agent",
        description: "A utility for extraction of information from user agent header values",
        classname: "org.elasticsearch.useragent.UserAgentPlugin",
        extended_plugins: &[],
    },
];

/// NodesInfoMetrics.Metric.allMetrics()
const ALLOWED_METRICS: [&str; 12] = [
    "settings",
    "os",
    "process",
    "jvm",
    "thread_pool",
    "transport",
    "http",
    "remote_cluster_server",
    "plugins",
    "ingest",
    "aggregations",
    "indices",
];

/// HttpTransportSettings.SETTING_HTTP_MAX_CONTENT_LENGTH default (100mb)
pub const MAX_CONTENT_LENGTH: u64 = 100 * 1024 * 1024;
/// monitor.os.refresh_interval and monitor.process.refresh_interval defaults
const REFRESH_INTERVAL_MS: i64 = 1000;

/// The aggregations this node serves, with their value source types, both
/// in name order: AggregationInfo of the ValuesSourceRegistry that
/// SearchModule and the modules build (registerUsage gives `other`,
/// register(..., true) the type's typeName, the core and time series
/// value source types).
const AGGREGATIONS: [(&str, &[&str]); 44] = [
    ("adjacency_matrix", &["other"]),
    ("auto_date_histogram", &["boolean", "date", "numeric"]),
    ("avg", &["boolean", "counter", "date", "numeric"]),
    ("cardinality", &["boolean", "counter", "date", "geopoint", "ip", "keyword", "numeric", "range"]),
    ("composite", &["other"]),
    ("date_histogram", &["date", "numeric", "range"]),
    ("date_range", &["boolean", "date", "numeric"]),
    ("diversified_sampler", &["boolean", "date", "keyword", "numeric"]),
    ("extended_stats", &["boolean", "counter", "date", "numeric"]),
    ("filter", &["other"]),
    ("filters", &["other"]),
    ("geo_bounds", &["geopoint", "position"]),
    ("geo_centroid", &["geopoint", "position"]),
    ("geo_distance", &["geopoint"]),
    ("geohash_grid", &["geopoint"]),
    ("geotile_grid", &["geopoint"]),
    ("global", &["other"]),
    ("histogram", &["boolean", "counter", "date", "numeric", "range"]),
    ("ip_prefix", &["ip"]),
    ("ip_range", &["ip"]),
    ("matrix_stats", &["other"]),
    ("max", &["boolean", "counter", "date", "numeric"]),
    ("median_absolute_deviation", &["counter", "numeric"]),
    ("min", &["boolean", "counter", "date", "numeric"]),
    ("missing", &["boolean", "date", "geopoint", "ip", "keyword", "numeric", "range"]),
    ("nested", &["other"]),
    ("percentile_ranks", &["boolean", "counter", "date", "numeric"]),
    ("percentiles", &["boolean", "counter", "date", "numeric"]),
    ("random_sampler", &["other"]),
    ("range", &["boolean", "counter", "date", "numeric"]),
    ("rare_terms", &["boolean", "date", "ip", "keyword", "numeric"]),
    ("reverse_nested", &["other"]),
    ("sampler", &["other"]),
    ("scripted_metric", &["other"]),
    ("significant_terms", &["boolean", "date", "ip", "keyword", "numeric"]),
    ("significant_text", &["other"]),
    ("stats", &["boolean", "counter", "date", "numeric"]),
    ("sum", &["boolean", "counter", "date", "numeric"]),
    ("terms", &["boolean", "date", "ip", "keyword", "numeric"]),
    ("time_series", &["other"]),
    ("top_hits", &["other"]),
    ("value_count", &["boolean", "counter", "date", "geopoint", "ip", "keyword", "numeric", "range"]),
    ("variable_width_histogram", &["counter", "numeric"]),
    ("weighted_avg", &["numeric"]),
];

/// Strings.tokenizeToStringArray(s, ","): trimmed, empty tokens dropped
fn tokenize(s: &str) -> Vec<String> {
    s.split(',').map(str::trim).filter(|t| !t.is_empty()).map(str::to_string).collect()
}

/// Regex.simpleMatch
fn simple_match(pattern: &str, value: &str) -> bool {
    crate::glob::glob_match(pattern, value)
}

/// The role names DiscoveryNodeRole.roles() holds
const KNOWN_ROLES: [&str; 14] = [
    "data",
    "data_cold",
    "data_content",
    "data_frozen",
    "data_hot",
    "data_warm",
    "index",
    "ingest",
    "master",
    "ml",
    "remote_cluster_client",
    "search",
    "transform",
    "voting_only",
];

/// What DiscoveryNodes.resolveNodes looks at in a node.
struct NodeView<'a> {
    id: &'a str,
    name: &'a str,
    host_address: &'a str,
    host_name: &'a str,
    roles: Vec<&'a str>,
    attributes: Vec<(&'a str, &'a str)>,
}

impl NodeView<'_> {
    /// DiscoveryNodeRole.canContainData of one of its roles
    fn can_contain_data(&self) -> bool {
        self.roles.iter().any(|r| r.starts_with("data") || *r == "index" || *r == "search")
    }
}

/// DiscoveryNodes.resolveNodes over this node (the elected master) and
/// the nodes that joined it: whether this node is selected, and each
/// other node.
pub(crate) fn resolve_cluster_nodes(
    local: &LocalNode,
    others: &[es_transport::discovery::DiscoveryNode],
    ids: &[String],
) -> Result<(bool, Vec<bool>), EsException> {
    let mut views = vec![NodeView {
        id: &local.id,
        name: &local.name,
        host_address: &local.host_address,
        host_name: &local.host_name,
        roles: local.roles.clone(),
        attributes: local.attributes.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect(),
    }];
    for n in others {
        views.push(NodeView {
            id: &n.id,
            name: &n.name,
            host_address: &n.host_address,
            host_name: &n.host_name,
            roles: n.roles.iter().map(String::as_str).collect(),
            attributes: n.attributes.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect(),
        });
    }
    let mut selected = vec![ids.is_empty(); views.len()];
    for id in ids {
        if id == "_local" || id == "_master" {
            selected[0] = true;
            continue;
        }
        if let Some(i) = views.iter().position(|v| v.id == id) {
            selected[i] = true;
            continue;
        }
        for (i, v) in views.iter().enumerate() {
            if id == "_all" || simple_match(id, v.name) || simple_match(id, v.host_address) || simple_match(id, v.host_name) {
                selected[i] = true;
            }
        }
        let Some((attr, value)) = id.split_once(':') else { continue };
        if KNOWN_ROLES.contains(&attr) {
            // Booleans.parseBoolean(value, true): the value is never null
            let add = parse_boolean(value)?;
            for (i, v) in views.iter().enumerate() {
                // data matches any role that can contain data; a data_
                // role matches itself or data; any other role must be held
                let has = match attr {
                    "data" => v.can_contain_data(),
                    r if r.starts_with("data_") => v.roles.iter().any(|x| *x == r || *x == "data"),
                    r => v.roles.contains(&r),
                };
                if has {
                    selected[i] = add;
                }
            }
        } else if attr == "coordinating_only" {
            let add = parse_boolean(value)?;
            for (i, v) in views.iter().enumerate() {
                if v.roles.is_empty() {
                    selected[i] = add;
                }
            }
        } else {
            // a role no plugin of this node defines, then the attributes
            for (i, v) in views.iter().enumerate() {
                if v.roles.iter().any(|r| *r == attr && !KNOWN_ROLES.contains(r)) {
                    selected[i] = parse_boolean(value)?;
                }
            }
            for (i, v) in views.iter().enumerate() {
                if v.attributes.iter().any(|(k, x)| simple_match(attr, k) && simple_match(value, x)) {
                    selected[i] = true;
                }
            }
        }
    }
    let local_selected = selected[0];
    Ok((local_selected, selected.split_off(1)))
}

/// DiscoveryNodes.resolveNodes over this one-node cluster: whether the
/// local node is selected.
pub(crate) fn resolve_nodes(local: &LocalNode, ids: &[String]) -> Result<bool, EsException> {
    Ok(resolve_cluster_nodes(local, &[], ids)?.0)
}

/// RestNodesInfoAction.prepareRequest, then the nodes' responses.
pub fn nodes_info(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let node_id_param = req.param("nodeId");
    let metrics_param = req.param("metrics");
    let (node_ids, metrics): (Vec<String>, Vec<String>) = match (&node_id_param, &metrics_param) {
        // /_nodes/os: metrics where a node id could be
        (Some(node_id), None) => {
            let set = tokenize(node_id);
            if set.iter().all(|m| ALLOWED_METRICS.contains(&m.as_str())) {
                (vec!["_all".into()], set)
            } else {
                (tokenize(node_id), vec!["_all".into()])
            }
        }
        _ => (
            tokenize(node_id_param.as_deref().unwrap_or("_all")),
            tokenize(metrics_param.as_deref().unwrap_or("_all")),
        ),
    };
    let timeout = req.param_as_time("timeout")?;
    // response params (Settings.FORMAT_PARAMS); addFilterSettingParams
    // replaces settings_filter with the filtered settings' patterns, none of
    // which this node holds
    let flat_settings = req.param("flat_settings");
    let _settings_filter = req.param("settings_filter");
    req.finish_prepare()?;
    // nodesInfoRequest.all(), or the allowed metrics named (unknown ones
    // disregarded)
    let all = metrics.len() == 1 && metrics[0] == "_all";
    let wants = |m: &str| all || metrics.iter().any(|x| x == m);

    let followers = crate::node_fanout::followers(node);
    let others: Vec<_> = followers.iter().map(|(n, _)| n.clone()).collect();
    let (selected, others_selected) = resolve_cluster_nodes(&node.local, &others, &node_ids)?;
    let targets: Vec<_> = followers.into_iter().zip(others_selected).filter(|(_, s)| *s).map(|(f, _)| f).collect();
    let human = req.human();
    let mut nodes = Vec::new();
    let mut failures = Vec::new();
    let total = usize::from(selected) + targets.len();
    if selected {
        nodes.push(node_xcontent(node, &wants, human, flat_settings.as_deref())?);
    }
    if !targets.is_empty() {
        // NodesInfoRequest.requestedMetrics: every metric, or those named
        // that exist
        let requested: Vec<String> = ALLOWED_METRICS.iter().filter(|m| wants(m)).map(|m| m.to_string()).collect();
        let mut out = es_codec::stream::StreamOut::new();
        es_transport::node_info::write_request(&mut out, &requested);
        let body = out.into_bytes();
        let timeout = crate::node_fanout::timeout_of(timeout.filter(|t| *t >= 0).map(|t| std::time::Duration::from_millis(t as u64)));
        let answers = crate::node_fanout::send_to_nodes(&targets, es_transport::node_info::NODE_ACTION_NAME, &body, timeout);
        let flat = flat_of(flat_settings.as_deref())?;
        for ((n, _), answer) in targets.iter().zip(answers) {
            match answer.and_then(|bytes| {
                es_transport::node_info::NodeInfo::read(&bytes).map_err(|e| crate::node_fanout::unreadable(&n.id, "node info", e))
            }) {
                Ok(info) => nodes.push(joined_node_xcontent(&info, human, flat)),
                Err(e) => failures.push(e),
            }
        }
    }
    let body = format!(
        r#"{{{},"cluster_name":{},"nodes":{{{}}}}}"#,
        crate::node_fanout::nodes_header(total, nodes.len(), &failures),
        string(&node.settings.cluster_name),
        nodes.join(",")
    );
    Ok(Response::json(200, body))
}

/// Settings.toXContent's flat_settings flag (paramAsBoolean)
fn flat_of(flat_settings: Option<&str>) -> Result<bool, EsException> {
    match flat_settings {
        None => Ok(false),
        Some("") => Ok(true),
        Some(v) => parse_boolean(v),
    }
}

/// TransportInfo.formatPublishAddressString (HttpInfo,
/// RemoteClusterServerInfo alike): a host name before the address
fn publish_address(a: &es_transport::discovery::TransportAddress) -> String {
    if a.host_string.parse::<std::net::IpAddr>().is_ok() {
        a.describe()
    } else {
        format!("{}/{}", a.host_string, a.describe())
    }
}

fn bound_addresses(b: &mut XContentBuilder, a: &es_transport::node_info::BoundAddress) {
    b.start_array("bound_address");
    for x in &a.bound {
        b.value_str(&x.describe());
    }
    b.end_array();
    b.field_str("publish_address", &publish_address(&a.publish));
}

fn string_array(b: &mut XContentBuilder, name: &str, values: &[String]) {
    b.start_array(name);
    for v in values {
        b.value_str(v);
    }
    b.end_array();
}

/// PluginDescriptor.toXContentFragment; the settings enabling a native
/// controller are not on the wire, so none
fn plugin_fields(b: &mut XContentBuilder, d: &es_transport::node_info::PluginDescriptor) {
    b.field_str("name", &d.name);
    b.field_str("version", &d.version);
    b.field_str("elasticsearch_version", &d.elasticsearch_version);
    b.field_str("java_version", &d.java_version);
    b.field_str("description", &d.description);
    b.field_opt_str("classname", d.classname.as_deref());
    string_array(b, "extended_plugins", &d.extended_plugins);
    b.field_bool("has_native_controller", d.has_native_controller);
    b.start_array("native_controller_enabled_settings");
    b.end_array();
    b.field_bool("licensed", d.licensed);
}

/// PluginRuntimeInfo.toXContent
pub(crate) fn plugin_runtime_xcontent(b: &mut XContentBuilder, p: &es_transport::node_info::PluginRuntimeInfo) {
    b.start_object(None);
    plugin_fields(b, &p.descriptor);
    b.field_bool("is_official", p.official);
    if let Some(api) = &p.api {
        string_array(b, "legacy_interfaces", &api.legacy_interfaces);
        string_array(b, "legacy_methods", &api.legacy_methods);
    }
    b.end_object();
}

/// NodesInfoResponse.toXContent of a node that joined this one, from
/// its answer
/// JvmInfo.toXContent
fn jvm_info_xcontent(b: &mut XContentBuilder, jvm: &es_transport::node_info::JvmInfo) {
    b.start_object(Some("jvm"));
    b.field_i64("pid", jvm.pid);
    b.field_str("version", &jvm.version);
    b.field_str("vm_name", &jvm.vm_name);
    b.field_str("vm_version", &jvm.vm_version);
    b.field_str("vm_vendor", &jvm.vm_vendor);
    match jvm.using_bundled_jdk {
        Some(v) => b.field_bool("using_bundled_jdk", v),
        None => b.field_null("using_bundled_jdk"),
    };
    crate::recovery::timestamp_fields(b, "start_time_in_millis", "start_time", jvm.start_time);
    b.start_object(Some("mem"));
    let m = &jvm.mem;
    b.human_readable_bytes("heap_init_in_bytes", "heap_init", m.heap_init);
    b.human_readable_bytes("heap_max_in_bytes", "heap_max", m.heap_max);
    b.human_readable_bytes("non_heap_init_in_bytes", "non_heap_init", m.non_heap_init);
    b.human_readable_bytes("non_heap_max_in_bytes", "non_heap_max", m.non_heap_max);
    b.human_readable_bytes("direct_max_in_bytes", "direct_max", m.direct_memory_max);
    b.end_object();
    string_array(b, "gc_collectors", &jvm.gc_collectors);
    string_array(b, "memory_pools", &jvm.memory_pools);
    b.field_str("using_compressed_ordinary_object_pointers", &jvm.use_compressed_oops);
    string_array(b, "input_arguments", &jvm.input_arguments);
    b.end_object();
}

fn joined_node_xcontent(info: &es_transport::node_info::NodeInfo, human: bool, flat: bool) -> String {
    let n = &info.node;
    let mut b = XContentBuilder::new(human);
    b.start_object(None);
    b.field_str("name", &n.name);
    b.field_str("transport_address", &n.address.describe());
    b.field_str("host", &n.host_name);
    b.field_str("ip", &n.host_address);
    b.field_str("version", &info.version);
    b.field_i64("transport_version", i64::from(info.compatibility_versions.transport_version));
    b.field_i64("index_version", i64::from(info.index_version));
    b.start_object(Some("component_versions"));
    for (name, version) in &info.component_versions {
        b.field_i64(name, i64::from(*version));
    }
    b.end_object();
    b.field_str("build_flavor", &info.build.flavor);
    // Build.Type.fromDisplayName(name, false): an unknown type is UNKNOWN
    let build_type = info.build.build_type.as_str();
    b.field_str("build_type", if ["deb", "docker", "rpm", "tar", "zip"].contains(&build_type) { build_type } else { "unknown" });
    b.field_str("build_hash", &info.build.hash);
    if let Some(buffer) = info.total_indexing_buffer {
        // humanReadableField(raw, readable, ...) given the names the other
        // way round (sic): the bytes under total_indexing_buffer, the
        // readable size under total_indexing_buffer_in_bytes
        b.human_readable_bytes("total_indexing_buffer", "total_indexing_buffer_in_bytes", buffer);
    }
    string_array(&mut b, "roles", &n.roles);
    if !n.attributes.is_empty() {
        b.start_object(Some("attributes"));
        for (k, v) in &n.attributes {
            b.field_str(k, v);
        }
        b.end_object();
    }
    if let Some(settings) = &info.settings {
        b.field_raw("settings", &format!("{{{}}}", to_xcontent(settings, flat)));
    }
    if let Some(os) = &info.os {
        b.start_object(Some("os"));
        b.human_readable_time_millis("refresh_interval_in_millis", "refresh_interval", os.refresh_interval_ms);
        for (name, value) in [("name", &os.name), ("pretty_name", &os.pretty_name), ("arch", &os.arch), ("version", &os.version)] {
            if let Some(v) = value {
                b.field_str(name, v);
            }
        }
        b.field_i64("available_processors", i64::from(os.available_processors));
        // Processors.roundUp
        b.field_i64("allocated_processors", os.allocated_processors.ceil() as i64);
        b.end_object();
    }
    if let Some(p) = &info.process {
        b.start_object(Some("process"));
        b.human_readable_time_millis("refresh_interval_in_millis", "refresh_interval", p.refresh_interval_ms);
        b.field_i64("id", p.id);
        b.field_bool("mlockall", p.mlockall);
        b.end_object();
    }
    if let Some(jvm) = &info.jvm {
        jvm_info_xcontent(&mut b, jvm);
    }
    if let Some(pools) = &info.thread_pool {
        b.start_object(Some("thread_pool"));
        for p in pools {
            b.start_object(Some(&p.name));
            b.field_str("type", &p.pool_type);
            if p.pool_type == "scaling" {
                b.field_i64("core", i64::from(p.min));
                b.field_i64("max", i64::from(p.max));
            } else {
                b.field_i64("size", i64::from(p.max));
            }
            if let Some(k) = &p.keep_alive {
                // TimeValue.toString
                b.field_str("keep_alive", &es_index::settings::human_readable_time(k.duration, k.nanos_per_unit));
            }
            b.field_i64("queue_size", p.queue_size.unwrap_or(-1));
            b.end_object();
        }
        b.end_object();
    }
    if let Some(t) = &info.transport {
        b.start_object(Some("transport"));
        bound_addresses(&mut b, &t.address);
        b.start_object(Some("profiles"));
        for (name, address) in &t.profiles {
            b.start_object(Some(name));
            bound_addresses(&mut b, address);
            b.end_object();
        }
        b.end_object();
        b.end_object();
    }
    if let Some((address, max_content_length)) = &info.http {
        b.start_object(Some("http"));
        bound_addresses(&mut b, address);
        b.human_readable_bytes("max_content_length_in_bytes", "max_content_length", *max_content_length);
        b.end_object();
    }
    if let Some(address) = &info.remote_cluster_server {
        b.start_object(Some("remote_cluster_server"));
        bound_addresses(&mut b, address);
        b.end_object();
    }
    if let Some(pm) = &info.plugins {
        b.start_array("plugins");
        for p in &pm.plugins {
            plugin_runtime_xcontent(&mut b, p);
        }
        b.end_array();
        // PluginsAndModules.getModuleInfos: sorted by name
        let mut modules: Vec<_> = pm.modules.iter().collect();
        modules.sort_by(|x, y| x.name.cmp(&y.name));
        b.start_array("modules");
        for m in modules {
            b.start_object(None);
            plugin_fields(&mut b, m);
            b.end_object();
        }
        b.end_array();
    }
    if let Some(types) = &info.ingest {
        b.start_object(Some("ingest"));
        b.start_array("processors");
        for t in types {
            b.start_object(None);
            b.field_str("type", t);
            b.end_object();
        }
        b.end_array();
        b.end_object();
    }
    if let Some(aggs) = &info.aggregations {
        b.start_object(Some("aggregations"));
        for (name, types) in aggs {
            b.start_object(Some(name));
            string_array(&mut b, "types", types);
            b.end_object();
        }
        b.end_object();
    }
    b.end_object();
    format!("{}:{}", string(&n.id), b.into_string())
}

/// XContentBuilder.humanReadableField over the refresh interval (a
/// TimeValue of 1000ms prints as `1s`)
fn time_field(raw: &str, readable: &str, ms: i64, human: bool) -> String {
    debug_assert_eq!(ms, REFRESH_INTERVAL_MS);
    let mut out = String::new();
    if human {
        out.push_str(&format!(r#"{}:"1s","#, string(readable)));
    }
    out.push_str(&format!("{}:{ms}", string(raw)));
    out
}

/// NodesInfoResponse.toXContent of one node.
fn node_xcontent(node: &Node, wants: &dyn Fn(&str) -> bool, human: bool, flat_settings: Option<&str>) -> Result<String, EsException> {
    let local = &node.local;
    let mut f = vec![
        format!(r#""name":{}"#, string(&local.name)),
        format!(r#""transport_address":{}"#, string(&local.transport_address)),
        format!(r#""host":{}"#, string(&local.host_name)),
        format!(r#""ip":{}"#, string(&local.host_address)),
        format!(r#""version":{}"#, string(crate::local_node::VERSION)),
        format!(r#""transport_version":{}"#, es_codec::index_metadata::TRANSPORT_VERSION),
        format!(r#""index_version":{}"#, crate::local_node::MAX_INDEX_VERSION),
        // no plugin declares a component version
        r#""component_versions":{}"#.to_string(),
        r#""build_flavor":"default""#.to_string(),
        format!(r#""build_type":{}"#, string(crate::root::BUILD_TYPE)),
        format!(r#""build_hash":{}"#, string(crate::root::BUILD_HASH)),
    ];
    if wants("indices") {
        // IndicesService.getTotalIndexingBufferBytes, as humanReadableField
        // given the names the other way round (sic): the bytes under
        // total_indexing_buffer, the readable size under
        // total_indexing_buffer_in_bytes
        let buffer = es_index::indexing_memory::controller().indexing_buffer_size();
        let mut b = XContentBuilder::new(human);
        b.start_object(None);
        b.human_readable_bytes("total_indexing_buffer", "total_indexing_buffer_in_bytes", buffer);
        b.end_object();
        let rendered = b.into_string();
        f.push(rendered[1..rendered.len() - 1].to_string());
    }
    let roles: Vec<String> = local.roles.iter().map(|r| string(r)).collect();
    f.push(format!(r#""roles":[{}]"#, roles.join(",")));
    if !local.attributes.is_empty() {
        let attrs: Vec<String> = local.attributes.iter().map(|(k, v)| format!("{}:{}", string(k), string(v))).collect();
        f.push(format!(r#""attributes":{{{}}}"#, attrs.join(",")));
    }
    if wants("settings") {
        // Settings.toXContent reads flat_settings with paramAsBoolean
        let flat = match flat_settings {
            None => false,
            Some("") => true,
            Some(v) => parse_boolean(v)?,
        };
        f.push(format!(r#""settings":{{{}}}"#, to_xcontent(&node.settings.given, flat)));
    }
    if wants("os") {
        let os = os_info();
        let mut members = vec![time_field("refresh_interval_in_millis", "refresh_interval", REFRESH_INTERVAL_MS, human)];
        members.push(format!(r#""name":{}"#, string(&os.name)));
        members.push(format!(r#""pretty_name":{}"#, string(&os.pretty_name)));
        members.push(format!(r#""arch":{}"#, string(&os.arch)));
        members.push(format!(r#""version":{}"#, string(&os.version)));
        members.push(format!(r#""available_processors":{}"#, crate::thread_pool::available_processors()));
        members.push(format!(r#""allocated_processors":{}"#, crate::thread_pool::allocated_processors()));
        f.push(format!(r#""os":{{{}}}"#, members.join(",")));
    }
    if wants("process") {
        f.push(format!(
            r#""process":{{{},"id":{},"mlockall":false}}"#,
            time_field("refresh_interval_in_millis", "refresh_interval", REFRESH_INTERVAL_MS, human),
            std::process::id()
        ));
    }
    if wants("jvm") {
        let mut b = XContentBuilder::new(human);
        b.start_object(None);
        jvm_info_xcontent(&mut b, &local_jvm_info());
        b.end_object();
        let object = b.into_string();
        f.push(object[1..object.len() - 1].to_string());
    }
    if wants("thread_pool") {
        // ThreadPoolInfo: each pool, in the executors' order
        let mut members = Vec::new();
        for p in node.thread_pools.infos() {
            let mut m = vec![format!(r#""type":{}"#, string(p.kind.name()))];
            match p.kind {
                crate::thread_pool::PoolType::Scaling => {
                    m.push(format!(r#""core":{}"#, p.min));
                    m.push(format!(r#""max":{}"#, p.max));
                }
                crate::thread_pool::PoolType::Fixed => m.push(format!(r#""size":{}"#, p.max)),
            }
            if let Some(k) = p.keep_alive {
                // TimeValue.toString
                m.push(format!(r#""keep_alive":{}"#, string(&es_index::settings::human_readable_time(k, 1_000_000))));
            }
            m.push(format!(r#""queue_size":{}"#, p.queue_size.unwrap_or(-1)));
            members.push(format!("{}:{{{}}}", string(p.name), m.join(",")));
        }
        f.push(format!(r#""thread_pool":{{{}}}"#, members.join(",")));
    }
    if wants("transport") {
        // TransportInfo: no profile but the default one
        if let Some((bound, publish)) = &local.transport_info {
            f.push(format!(
                r#""transport":{{"bound_address":[{}],"publish_address":{},"profiles":{{}}}}"#,
                bound.iter().map(|b| string(b)).collect::<Vec<_>>().join(","),
                string(publish)
            ));
        }
    }
    if wants("http") {
        let mut members = vec![
            format!(r#""bound_address":[{}]"#, local.http_bound.iter().map(|b| string(b)).collect::<Vec<_>>().join(",")),
            format!(r#""publish_address":{}"#, string(&local.http_publish)),
        ];
        if human {
            members.push(r#""max_content_length":"100mb""#.to_string());
        }
        members.push(format!(r#""max_content_length_in_bytes":{MAX_CONTENT_LENGTH}"#));
        f.push(format!(r#""http":{{{}}}"#, members.join(",")));
    }
    if wants("plugins") {
        let plugins: Vec<String> = crate::plugins::loaded().iter().map(crate::plugins::LoadedPlugin::to_json).collect();
        f.push(format!(r#""plugins":[{}]"#, plugins.join(",")));
        // PluginsAndModules.getModuleInfos: sorted by name
        let modules: Vec<String> = MODULES
            .iter()
            .map(|m| {
                let extended: Vec<String> = m.extended_plugins.iter().map(|p| string(p)).collect();
                format!(
                    r#"{{"name":{},"version":{v},"elasticsearch_version":{v},"java_version":{},"description":{},"classname":{},"extended_plugins":[{}],"has_native_controller":false,"native_controller_enabled_settings":[],"licensed":false}}"#,
                    string(m.name),
                    string(MODULE_JAVA_VERSION),
                    string(m.description),
                    string(m.classname),
                    extended.join(","),
                    v = string(crate::root::VERSION_NUMBER),
                )
            })
            .collect();
        f.push(format!(r#""modules":[{}]"#, modules.join(",")));
    }
    if wants("ingest") {
        // IngestInfo: the processor types, in TreeSet order
        let types: Vec<String> = crate::ingest::PROCESSOR_TYPES.iter().map(|t| format!(r#"{{"type":{}}}"#, string(t))).collect();
        f.push(format!(r#""ingest":{{"processors":[{}]}}"#, types.join(",")));
    }
    if wants("aggregations") {
        let members: Vec<String> = AGGREGATIONS
            .iter()
            .map(|(name, types)| {
                let t: Vec<String> = types.iter().map(|x| string(x)).collect();
                format!(r#"{}:{{"types":[{}]}}"#, string(name), t.join(","))
            })
            .collect();
        f.push(format!(r#""aggregations":{{{}}}"#, members.join(",")));
    }
    Ok(format!("{}:{{{}}}", string(&local.id), f.join(",")))
}

/// A transport address as text ("ip:port", an IPv6 address in brackets)
fn wire_address(text: &str) -> Result<es_transport::discovery::TransportAddress, EsException> {
    text.parse::<std::net::SocketAddr>()
        .map(|a| es_transport::discovery::TransportAddress::of(&a))
        .map_err(|_| EsException::internal(format!("the address [{text}] is not an ip and port")))
}

fn bound_address(bound: &[String], publish: &str) -> Result<es_transport::node_info::BoundAddress, EsException> {
    Ok(es_transport::node_info::BoundAddress {
        bound: bound.iter().map(|b| wire_address(b)).collect::<Result<_, _>>()?,
        publish: wire_address(publish)?,
    })
}

/// TransportNodesInfoAction.nodeOperation (NodeService.info): this
/// node's information, the sections the request names; the same as
/// GET /_nodes renders, so no JVM section and no total indexing buffer
pub fn transport_handler(node: std::sync::Arc<Node>, local: es_transport::discovery::DiscoveryNode) -> es_transport::server::RequestHandler {
    std::sync::Arc::new(move |body: &[u8], _version| {
        let metrics =
            es_transport::node_info::read_request(body).map_err(|e| es_transport::exception::WireException::illegal_state(e.0))?;
        let info = wire_node_info(&node, &local, &metrics).map_err(|e| es_transport::exception::from_es_exception(&e))?;
        let mut out = es_codec::stream::StreamOut::new();
        info.write(&mut out);
        Ok(out.into_bytes())
    })
}

pub(crate) fn wire_node_info(
    node: &Node,
    local_node: &es_transport::discovery::DiscoveryNode,
    metrics: &[String],
) -> Result<es_transport::node_info::NodeInfo, EsException> {
    use es_transport::node_info::*;
    let wants = |m: &str| metrics.iter().any(|x| x == m);
    let local = &node.local;
    let date = crate::root::BUILD_DATE.to_string();
    let build = Build {
        flavor: "default".into(),
        build_type: crate::root::BUILD_TYPE.into(),
        hash: crate::root::BUILD_HASH.into(),
        display_string: format!("[{}][{}][{}][{}]", crate::root::BUILD_TYPE, crate::root::BUILD_HASH, date, crate::local_node::VERSION),
        date,
        version: crate::local_node::VERSION.into(),
        qualifier: None,
        snapshot: false,
        min_wire_compat_version: crate::root::MIN_WIRE_COMPAT_VERSION.into(),
        min_index_compat_version: crate::root::MIN_INDEX_COMPAT_VERSION.into(),
    };
    let os = wants("os").then(|| {
        let names = os_info();
        OsInfo {
            refresh_interval_ms: REFRESH_INTERVAL_MS,
            available_processors: crate::thread_pool::available_processors(),
            allocated_processors: f64::from(crate::thread_pool::allocated_processors()),
            name: Some(names.name),
            pretty_name: Some(names.pretty_name),
            arch: Some(names.arch),
            version: Some(names.version),
        }
    });
    let process =
        wants("process").then(|| ProcessInfo { refresh_interval_ms: REFRESH_INTERVAL_MS, id: i64::from(std::process::id()), mlockall: false });
    let thread_pool = wants("thread_pool").then(|| {
        node.thread_pools
            .infos()
            .iter()
            .map(|p| ThreadPoolInfo {
                name: p.name.to_string(),
                pool_type: p.kind.name().to_string(),
                min: p.min,
                max: p.max,
                keep_alive: p.keep_alive.map(|ms| es_index::rollover::TimeValue { duration: ms, nanos_per_unit: 1_000_000 }),
                queue_size: p.queue_size,
            })
            .collect()
    });
    let transport = match (&local.transport_info, wants("transport")) {
        (Some((bound, publish)), true) => Some(TransportInfo { address: bound_address(bound, publish)?, profiles: Vec::new() }),
        _ => None,
    };
    let http = if wants("http") {
        Some((bound_address(&local.http_bound, &local.http_publish)?, MAX_CONTENT_LENGTH as i64))
    } else {
        None
    };
    let plugins = wants("plugins").then(|| PluginsAndModules {
        plugins: crate::plugins::loaded()
            .iter()
            .map(|p| {
                let d = &p.descriptor;
                PluginRuntimeInfo {
                    descriptor: PluginDescriptor {
                        name: d.name.clone(),
                        description: d.description.clone(),
                        version: d.version.clone(),
                        elasticsearch_version: d.elasticsearch_version.clone(),
                        java_version: d.java_version.clone(),
                        classname: d.classname.clone(),
                        module_name: d.module_name.clone(),
                        extended_plugins: d.extended_plugins.clone(),
                        has_native_controller: d.has_native_controller,
                        licensed: d.licensed,
                        modular: d.is_modular,
                        stable: d.is_stable,
                    },
                    official: p.is_official,
                    api: None,
                }
            })
            .collect(),
        modules: MODULES
            .iter()
            .map(|m| PluginDescriptor {
                name: m.name.into(),
                description: m.description.into(),
                version: crate::root::VERSION_NUMBER.into(),
                elasticsearch_version: crate::root::VERSION_NUMBER.into(),
                java_version: MODULE_JAVA_VERSION.into(),
                classname: Some(m.classname.into()),
                module_name: None,
                extended_plugins: m.extended_plugins.iter().map(|p| p.to_string()).collect(),
                has_native_controller: false,
                licensed: false,
                modular: false,
                stable: false,
            })
            .collect(),
    });
    let ingest = wants("ingest").then(|| crate::ingest::PROCESSOR_TYPES.iter().map(|t| t.to_string()).collect());
    let aggregations = wants("aggregations").then(|| {
        AGGREGATIONS.iter().map(|(name, types)| (name.to_string(), types.iter().map(|t| t.to_string()).collect())).collect()
    });
    Ok(NodeInfo {
        node: local_node.clone(),
        version: crate::local_node::VERSION.into(),
        compatibility_versions: es_transport::cluster_state::CompatibilityVersions::of(
            es_transport::version::TransportVersion::current().id(),
        ),
        index_version: crate::local_node::MAX_INDEX_VERSION,
        // no plugin declares a component version
        component_versions: Vec::new(),
        build,
        // IndicesService.getTotalIndexingBufferBytes
        total_indexing_buffer: wants("indices").then(|| es_index::indexing_memory::controller().indexing_buffer_size()),
        settings: wants("settings").then(|| node.settings.given.clone()),
        os,
        process,
        jvm: wants("jvm").then(local_jvm_info),
        thread_pool,
        transport,
        http,
        plugins,
        ingest,
        aggregations,
        remote_cluster_server: None,
    })
}

/// The os.* system properties a JDK reports on this host, and OsProbe's
/// pretty name.
struct OsNames {
    name: String,
    pretty_name: String,
    arch: String,
    version: String,
}

/// os.arch: the JDK names x86_64 `amd64` except on macOS
fn java_arch() -> String {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "x86_64") => "x86_64".into(),
        (_, "x86_64") => "amd64".into(),
        (_, "x86") => "x86".into(),
        (_, a) => a.into(),
    }
}

#[cfg(windows)]
fn os_info() -> OsNames {
    // RtlGetVersion: the true version (GetVersionEx lies to unmanifested
    // programs); the JDK names Windows 10 builds from 22000 on Windows 11,
    // and server editions by their build
    #[repr(C)]
    struct OsVersionInfoEx {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        csd: [u16; 128],
        sp_major: u16,
        sp_minor: u16,
        suite: u16,
        product_type: u8,
        reserved: u8,
    }
    #[link(name = "ntdll")]
    extern "system" {
        fn RtlGetVersion(info: *mut OsVersionInfoEx) -> i32;
    }
    let mut info = OsVersionInfoEx {
        size: std::mem::size_of::<OsVersionInfoEx>() as u32,
        major: 0,
        minor: 0,
        build: 0,
        platform: 0,
        csd: [0; 128],
        sp_major: 0,
        sp_minor: 0,
        suite: 0,
        product_type: 0,
        reserved: 0,
    };
    // SAFETY: RtlGetVersion fills the structure whose size it is given
    let ok = unsafe { RtlGetVersion(&mut info) } == 0;
    let (major, minor, build) = if ok { (info.major, info.minor, info.build) } else { (0, 0, 0) };
    // VER_NT_WORKSTATION = 1
    let workstation = info.product_type == 1;
    let name = match (major, minor) {
        (10, 0) if workstation && build >= 22000 => "Windows 11".to_string(),
        (10, 0) if workstation => "Windows 10".to_string(),
        (10, 0) if build >= 26100 => "Windows Server 2025".to_string(),
        (10, 0) if build >= 20348 => "Windows Server 2022".to_string(),
        (10, 0) if build >= 17763 => "Windows Server 2019".to_string(),
        (10, 0) => "Windows Server 2016".to_string(),
        (6, 3) if workstation => "Windows 8.1".to_string(),
        (6, 3) => "Windows Server 2012 R2".to_string(),
        _ => "Windows NT (unknown)".to_string(),
    };
    OsNames { pretty_name: name.clone(), name, arch: java_arch(), version: format!("{major}.{minor}") }
}

#[cfg(target_os = "linux")]
fn os_info() -> OsNames {
    let version = std::fs::read_to_string("/proc/sys/kernel/osrelease").map(|s| s.trim().to_string()).unwrap_or_default();
    // OsProbe.getPrettyName: PRETTY_NAME of /etc/os-release, else of
    // /usr/lib/os-release, its quotes removed; else the os name
    let pretty = ["/etc/os-release", "/usr/lib/os-release"]
        .iter()
        .find_map(|p| std::fs::read_to_string(p).ok())
        .and_then(|text| {
            text.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=")).map(|v| {
                let v = v.trim();
                let v = v.strip_prefix('"').and_then(|x| x.strip_suffix('"')).unwrap_or(v);
                let v = v.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')).unwrap_or(v);
                v.to_string()
            })
        })
        .unwrap_or_else(|| "Linux".to_string());
    OsNames { name: "Linux".into(), pretty_name: pretty, arch: java_arch(), version }
}

#[cfg(not(any(windows, target_os = "linux")))]
fn os_info() -> OsNames {
    let name = match std::env::consts::OS {
        "macos" => "Mac OS X".to_string(),
        other => other.to_string(),
    };
    OsNames { pretty_name: name.clone(), name, arch: java_arch(), version: String::new() }
}


/// The heap a JVM would report, as this node counts it: the memory its
/// circuit breakers and request cache are sized from (DIVERGENCES D-0070)
pub(crate) fn heap_basis() -> i64 {
    es_index::request_cache::default_heap(crate::os_probe::os_stats().mem_total)
}

/// JvmInfo of this node, which runs no JVM (DIVERGENCES D-0034): the
/// process's id and start time, the compiler that built it in place of
/// the VM, and as the heap the memory the node sizes its breakers from.
/// It has no JVM arguments, class path, system properties, garbage
/// collectors or memory pools.
pub(crate) fn local_jvm_info() -> es_transport::node_info::JvmInfo {
    const COMPILER: &str = env!("CZ_RUSTC_VERSION");
    // "rustc 1.93.0 (hash date)": the release, then the whole version
    let release = COMPILER.split_whitespace().nth(1).unwrap_or(COMPILER).to_string();
    let vm_version = COMPILER.strip_prefix("rustc ").unwrap_or(COMPILER).to_string();
    let heap = heap_basis();
    es_transport::node_info::JvmInfo {
        pid: i64::from(std::process::id()),
        version: release,
        vm_name: "rustc".into(),
        vm_version,
        vm_vendor: "The Rust Project".into(),
        using_bundled_jdk: None,
        start_time: crate::os_probe::process_start_millis(),
        input_arguments: Vec::new(),
        boot_class_path: String::new(),
        class_path: String::new(),
        system_properties: Vec::new(),
        mem: es_transport::node_info::JvmMem {
            heap_init: heap,
            heap_max: heap,
            non_heap_init: 0,
            non_heap_max: 0,
            direct_memory_max: 0,
        },
        gc_collectors: Vec::new(),
        memory_pools: Vec::new(),
        // JvmInfo's value when the VM does not tell
        use_compressed_oops: "unknown".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local() -> LocalNode {
        let mut settings = crate::action::NodeSettings::parse(&["node.name=n1".into(), "node.attr.zone=a".into()]).unwrap();
        settings.http_address = "127.0.0.1:9203".into();
        LocalNode::new("id1".into(), &settings)
    }

    #[test]
    fn a_joined_node_renders_from_its_answer() {
        let info = es_transport::node_info::NodeInfo::read(include_bytes!("../../es-transport/testdata/node_info_response.bin")).unwrap();
        let json = joined_node_xcontent(&info, false, true);
        let (id, body) = json.split_once(':').unwrap();
        assert_eq!(id, format!("\"{}\"", info.node.id));
        let v: serde_json::Value = serde_json::from_str(body).unwrap();
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "name",
                "transport_address",
                "host",
                "ip",
                "version",
                "transport_version",
                "index_version",
                "component_versions",
                "build_flavor",
                "build_type",
                "build_hash",
                "total_indexing_buffer",
                "roles",
                "attributes",
                "settings",
                "os",
                "process",
                "jvm",
                "thread_pool",
                "transport",
                "http",
                "plugins",
                "modules",
                "ingest",
                "aggregations"
            ]
        );
        assert_eq!(v["transport_address"], "127.0.0.1:9362");
        assert_eq!(v["jvm"]["mem"]["heap_max_in_bytes"], 536_870_912);
        assert_eq!(v["jvm"]["using_bundled_jdk"], true);
        assert_eq!(v["thread_pool"]["generic"]["keep_alive"], "30s");
        assert_eq!(v["thread_pool"]["generic"]["type"], "scaling");
        assert!(v["thread_pool"]["search"].get("size").is_some());
        assert_eq!(v["transport"]["profiles"], serde_json::json!({}));
        assert_eq!(v["http"]["max_content_length_in_bytes"], 104_857_600);
        assert_eq!(v["modules"][0]["name"], "aggregations");
        assert_eq!(v["modules"][0]["native_controller_enabled_settings"], serde_json::json!([]));
        assert_eq!(v["ingest"]["processors"][0]["type"], "remove");
        assert_eq!(v["settings"]["cluster.name"], "zzc");
        let human = joined_node_xcontent(&info, true, false);
        assert!(human.contains(r#""heap_max":"512mb","heap_max_in_bytes":536870912"#), "{human}");
        assert!(human.contains(r#""refresh_interval":"1s","refresh_interval_in_millis":1000"#));
        assert!(human.contains(r#""settings":{"cluster":{"name":"zzc"}"#));
    }

    #[test]
    fn nodes_resolve_over_the_joined_nodes() {
        let l = local();
        let joined = es_transport::discovery::DiscoveryNode {
            name: "es5".into(),
            id: "j1".into(),
            ephemeral_id: "e".into(),
            host_name: "h5".into(),
            host_address: "127.0.0.5".into(),
            address: es_transport::discovery::TransportAddress { address: vec![127, 0, 0, 5], host_string: "127.0.0.5".into(), port: 9365 },
            attributes: vec![("zone".into(), "b".into())],
            roles: Vec::new(),
            version: 0,
            min_index_version: 0,
            min_read_only_index_version: 0,
            max_index_version: 0,
            external_id: "es5".into(),
        };
        let r = |ids: &[&str]| {
            let (local, others) =
                resolve_cluster_nodes(&l, std::slice::from_ref(&joined), &ids.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap();
            (local, others[0])
        };
        assert_eq!(r(&[]), (true, true));
        assert_eq!(r(&["_local"]), (true, false));
        assert_eq!(r(&["j1"]), (false, true));
        assert_eq!(r(&["es*"]), (false, true));
        assert_eq!(r(&["zone:b"]), (false, true));
        assert_eq!(r(&["coordinating_only:true"]), (false, true));
        assert_eq!(r(&["_all", "coordinating_only:false"]), (true, false));
        assert_eq!(r(&["_all", "master:false"]), (false, true));
        assert_eq!(r(&["data:true"]), (true, false));
    }

    #[test]
    fn nodes_resolve_as_discovery_nodes_does() {
        let l = local();
        let ok = |ids: &[&str]| resolve_nodes(&l, &ids.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap();
        assert!(ok(&[]) && ok(&["_local"]) && ok(&["_master"]) && ok(&["id1"]) && ok(&["n*"]) && ok(&["127.0.0.1"]));
        assert!(ok(&["zone:a"]) && ok(&["master:true"]) && ok(&["data_hot:true"]));
        assert!(!ok(&["other"]) && !ok(&["zone:b"]) && !ok(&["_all", "master:false"]) && !ok(&["voting_only:true"]));
        assert!(resolve_nodes(&l, &["master:bogus".to_string()]).is_err());
    }

    #[test]
    fn java_os_arch() {
        assert!(!java_arch().is_empty());
    }
}
