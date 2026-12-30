// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/cluster/RestClusterStateAction.java (prepareRequest,
//     RestClusterStateResponse)
//   action/admin/cluster/state/ClusterStateRequest.java (defaults)
//   action/admin/cluster/state/TransportClusterStateAction.java
//     (localClusterStateOperation, buildResponse)
//   cluster/ClusterState.java (Metric, toXContentChunked, blocksXContentSingleProject,
//     indexRoutingTableXContent)
//   cluster/block/ClusterBlock.java (toXContent)
//   cluster/metadata/Metadata.java, cluster/metadata/ProjectMetadata.java
//     (toXContentChunked in the API context, single-project format)
//   cluster/metadata/IndexMetadata.java (Builder.toXContent, API context)
//   cluster/metadata/DataStreamAlias.java (toXContent, not binary)
//   cluster/metadata/IndexTemplateMetadata.java (Builder.toXContentWithTypes)
//   cluster/routing/ShardRouting.java, UnassignedInfo.java, AllocationId.java,
//     RelocationFailureInfo.java, RecoverySource.java (toXContent)
//   cluster/routing/RoutingNodes.java (unassigned and per-node shards)
//   cluster/version/CompatibilityVersions.java, cluster/ClusterFeatures.java (toXContent)
//
// `GET /_cluster/state[/{metric}[/{index}]]` of the single-node cluster
// this node leads. What the state holds here:
// - nodes: this node alone, the elected master; it declares no node
//   features and has no system index mappings (DIVERGENCES D-0034);
// - blocks: the blocks of each index (no global block is ever set);
// - metadata: the persisted global metadata and the indices' metadata;
// - routing: every primary started on this node, every replica unassigned
//   (es-index records why and since when);
// - the cluster state customs: the health metadata (no snapshot or restore
//   in progress is ever recorded in the state).
// Indices and the members of Elasticsearch's hash maps (blocks by index,
// customs, routing nodes) come out in name order (DIVERGENCES D-0011).

use std::time::{Duration, Instant};

use es_codec::index_metadata::{IndexMetadata, SettingValue};
use es_codec::smile::SmileValue;
use es_index::blocks::{BlockLevel, ClusterBlock};
use es_index::errors::EsException;
use es_index::indices::{AssignedReplica, ReplicaCopy, UnassignedPrimary, UnassignedReplica};
use es_index::templates::java_hash_ordered;
use serde_json::Value;

use crate::action::Node;
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::json::{string, value as json_value};
use crate::resolver::{concrete_index_names, Project};
use crate::rest::{parse_boolean, RestRequest};
use crate::settings_xcontent::{to_xcontent, Settings};

/// ClusterStateRequest.DEFAULT_WAIT_FOR_NODE_TIMEOUT
const DEFAULT_WAIT_FOR_TIMEOUT_MS: i64 = 60_000;
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// TransportVersion.current() of 9.6.0, as CompatibilityVersions prints it
const TRANSPORT_VERSION: &str = es_codec::index_metadata::TRANSPORT_VERSION;

/// ClusterState.Metric
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Metric {
    Version,
    MasterNode,
    Blocks,
    Nodes,
    Metadata,
    RoutingTable,
    RoutingNodes,
    Customs,
}

const ALL_METRICS: [Metric; 8] = [
    Metric::Version,
    Metric::MasterNode,
    Metric::Blocks,
    Metric::Nodes,
    Metric::Metadata,
    Metric::RoutingTable,
    Metric::RoutingNodes,
    Metric::Customs,
];

impl Metric {
    fn value(self) -> &'static str {
        match self {
            Metric::Version => "version",
            Metric::MasterNode => "master_node",
            Metric::Blocks => "blocks",
            Metric::Nodes => "nodes",
            Metric::Metadata => "metadata",
            Metric::RoutingTable => "routing_table",
            Metric::RoutingNodes => "routing_nodes",
            Metric::Customs => "customs",
        }
    }

    /// Metric.parseString(param, ignoreUnknown=true)
    fn parse_string(param: &str) -> Vec<Metric> {
        let mut result = Vec::new();
        for metric in split_string_by_comma(param) {
            if metric == "_all" {
                return ALL_METRICS.to_vec();
            }
            if let Some(m) = ALL_METRICS.iter().find(|m| m.value() == metric) {
                if !result.contains(m) {
                    result.push(*m);
                }
            }
        }
        result
    }
}

/// RestClusterStateAction.prepareRequest, then the transport action.
pub fn cluster_state(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    let options = IndicesOptions::from_request(req, IndicesOptions::LENIENT_EXPAND_OPEN)?;
    // RestUtils.consumeDeprecatedLocalParameter: validated, no effect (and a
    // deprecation warning)
    req.consume_deprecated_local_parameter()?;
    let wait_for_metadata_version =
        if req.has_param("wait_for_metadata_version") { Some(req.param_as_long("wait_for_metadata_version", 0)?) } else { None };
    let wait_for_timeout = req.param_as_time("wait_for_timeout")?.unwrap_or(DEFAULT_WAIT_FOR_TIMEOUT_MS);
    let indices = split_string_by_comma(&req.param("indices").unwrap_or_else(|| "_all".into()));
    let all_indices = indices.len() == 1 && indices[0] == "_all";
    // the metric parameter is read again while rendering (a response param)
    let metrics = Metric::parse_string(&req.param("metric").unwrap_or_else(|| "_all".into()));
    // settingsFilter.addFilterSettingParams replaces any settings_filter the
    // request gives with the patterns of the filtered settings; none of the
    // settings this node holds is filtered
    let _settings_filter = req.param("settings_filter");
    let flat_settings = req.param("flat_settings");
    if req.param_as_bool("multi_project", false)? {
        return Err(EsException::not_supported("the multi-project cluster state format is not supported yet"));
    }
    req.finish_prepare()?;
    let indices_service = node.indices_service()?;

    // localClusterStateOperation: wait for the metadata version, if asked
    let deadline = Instant::now() + Duration::from_millis(wait_for_timeout.max(0) as u64);
    let view = loop {
        let view = indices_service.state_view();
        let metadata_version = view.global.as_ref().and_then(|g| g.get("version")).and_then(SmileValue::as_i64).unwrap_or(0);
        match wait_for_metadata_version {
            Some(v) if metadata_version < v => {
                if Instant::now() >= deadline {
                    let body = format!(r#"{{"wait_for_timed_out":true,"cluster_name":{}}}"#, string(&node.settings.cluster_name));
                    return Ok(Response::json(200, body));
                }
                std::thread::sleep(POLL_INTERVAL);
            }
            _ => break view,
        }
    };

    // Settings.toXContent reads flat_settings with paramAsBoolean when the
    // first settings are written
    let flat = match flat_settings.as_deref() {
        None => false,
        Some("") => true,
        Some(v) => parse_boolean(v)?,
    };
    let project = Project::from_node(node)?;
    // buildResponse: the indices the request names, resolved
    let filtered: Option<Vec<String>> = if all_indices {
        None
    } else {
        Some(concrete_index_names(&project, options, true, &indices)?)
    };

    let mut fields = Vec::new();
    if wait_for_metadata_version.is_some() {
        fields.push(r#""wait_for_timed_out":false"#.to_string());
    }
    fields.push(format!(r#""cluster_name":{}"#, string(&node.settings.cluster_name)));
    let global = view.global.as_ref();
    let cluster_uuid = global.and_then(|g| g.get("cluster_uuid")).and_then(SmileValue::as_str).unwrap_or("_na_").to_string();
    fields.push(format!(r#""cluster_uuid":{}"#, string(&cluster_uuid)));
    if metrics.contains(&Metric::Version) {
        fields.push(format!(r#""version":{}"#, view.version));
        fields.push(format!(r#""state_uuid":{}"#, string(&view.state_uuid)));
    }
    if metrics.contains(&Metric::MasterNode) {
        fields.push(format!(r#""master_node":{}"#, string(&node.local.id)));
    }
    let routing = routing_entries(node, &project, filtered.as_deref())?;
    if metrics.contains(&Metric::Blocks) {
        fields.push(format!(r#""blocks":{}"#, blocks_xcontent(&project)));
    }
    if metrics.contains(&Metric::Nodes) {
        // this node, then the nodes that joined it
        let joined = node.coordinator.get().map(|c| c.nodes_part().nodes_after_local()).unwrap_or_default();
        let mut nodes = vec![node.local.to_xcontent()];
        nodes.extend(joined.iter().map(|(n, _, _)| discovery_node_xcontent(n)));
        fields.push(format!(r#""nodes":{{{}}}"#, nodes.join(",")));
        // CompatibilityVersions.toXContent: this node has no system index
        // mappings versions
        let mut versions = vec![format!(
            r#"{{"node_id":{},"transport_version":{},"mappings_versions":{{}}}}"#,
            string(&node.local.id),
            string(TRANSPORT_VERSION)
        )];
        for (n, v, _) in &joined {
            let mappings: Vec<String> =
                v.system_index_mappings.iter().map(|(name, version, hash)| format!(r#"{}:{{"version":{version},"hash":{hash}}}"#, string(name))).collect();
            versions.push(format!(
                r#"{{"node_id":{},"transport_version":{},"mappings_versions":{{{}}}}}"#,
                string(&n.id),
                string(&v.transport_version.to_string()),
                mappings.join(",")
            ));
        }
        fields.push(format!(r#""nodes_versions":[{}]"#, versions.join(",")));
        // ClusterFeatures.toXContentChunked: by node id, each node's
        // features sorted
        let mut features: Vec<(String, Vec<String>)> = vec![(node.local.id.clone(), Vec::new())];
        features.extend(joined.iter().map(|(n, _, f)| (n.id.clone(), f.clone())));
        features.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
        let features: Vec<String> = features
            .into_iter()
            .map(|(id, mut f)| {
                f.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
                let f: Vec<String> = f.iter().map(|x| string(x)).collect();
                format!(r#"{{"node_id":{},"features":[{}]}}"#, string(&id), f.join(","))
            })
            .collect();
        fields.push(format!(r#""nodes_features":[{}]"#, features.join(",")));
    }
    if metrics.contains(&Metric::Metadata) {
        fields.push(format!(r#""metadata":{}"#, metadata_xcontent(node, &view, &project, filtered.as_deref(), flat, req.human())?));
    }
    if metrics.contains(&Metric::RoutingTable) {
        let members: Vec<String> = routing.iter().map(|r| r.table_xcontent()).collect();
        fields.push(format!(r#""routing_table":{{"indices":{{{}}}}}"#, members.join(",")));
    }
    if metrics.contains(&Metric::RoutingNodes) {
        // RoutingNodes: the unassigned copies in routing table order, then
        // each data node with the copies assigned to it
        let unassigned: Vec<String> = routing.iter().flat_map(|r| r.unassigned_xcontent()).collect();
        let nodes: Vec<String> = data_node_order(node)
            .iter()
            .map(|id| {
                let assigned: Vec<String> = routing.iter().flat_map(|r| r.assigned_xcontent(id)).collect();
                format!("{}:[{}]", string(id), assigned.join(","))
            })
            .collect();
        fields.push(format!(r#""routing_nodes":{{"unassigned":[{}],"nodes":{{{}}}}}"#, unassigned.join(","), nodes.join(",")));
    }
    if metrics.contains(&Metric::Customs) {
        // the customs: the health metadata alone
        let health = crate::health_metadata::xcontent(&crate::health_metadata::health_metadata(node));
        fields.push(format!(r#""{}":{health}"#, es_transport::health_metadata::TYPE));
    }
    Ok(Response::json(200, format!("{{{}}}", fields.join(","))))
}

/// PersistentTasksCustomMetadata.combine of the cluster's and the project's
/// tasks (each in the API form): the larger last allocation id, the tasks
/// of both
fn combine_persistent_tasks(cluster: Option<Value>, project: Option<Value>) -> Option<Value> {
    match (cluster, project) {
        (None, None) => None,
        (Some(t), None) | (None, Some(t)) => Some(t),
        (Some(c), Some(p)) => {
            let last = |v: &Value| v.get("last_allocation_id").and_then(Value::as_i64).unwrap_or(0);
            let tasks = |v: &Value| v.get("tasks").and_then(Value::as_array).cloned().unwrap_or_default();
            let mut all = tasks(&c);
            all.extend(tasks(&p));
            Some(serde_json::json!({ "last_allocation_id": last(&c).max(last(&p)), "tasks": all }))
        }
    }
}

/// DiscoveryNode.toXContent of a node that joined this one
pub(crate) fn discovery_node_xcontent(n: &es_transport::discovery::DiscoveryNode) -> String {
    let attributes: Vec<String> = n.attributes.iter().map(|(k, v)| format!("{}:{}", string(k), string(v))).collect();
    let roles: Vec<String> = n.roles.iter().map(|r| string(r)).collect();
    format!(
        r#"{}:{{"name":{},"ephemeral_id":{},"transport_address":{},"external_id":{},"attributes":{{{}}},"roles":[{}],"version":{},"min_index_version":{},"max_index_version":{}}}"#,
        string(&n.id),
        string(&n.name),
        string(&n.ephemeral_id),
        string(&n.address.describe()),
        string(&n.external_id),
        attributes.join(","),
        roles.join(","),
        string(&es_transport::discovery::version_string(n.version)),
        n.min_index_version,
        n.max_index_version,
    )
}

/// ClusterBlock.toXContent
fn block_xcontent(b: &ClusterBlock, uuid: Option<&str>) -> String {
    // the levels are an EnumSet: in ClusterBlockLevel declaration order
    let order = [BlockLevel::Read, BlockLevel::Write, BlockLevel::MetadataRead, BlockLevel::MetadataWrite, BlockLevel::Refresh];
    let levels: Vec<String> = order
        .iter()
        .filter(|l| b.contains(**l))
        .map(|l| {
            string(match l {
                BlockLevel::Read => "read",
                BlockLevel::Write => "write",
                BlockLevel::MetadataRead => "metadata_read",
                BlockLevel::MetadataWrite => "metadata_write",
                BlockLevel::Refresh => "refresh",
            })
        })
        .collect();
    // every index block is non-retryable and persisted
    let uuid = uuid.map(|u| format!(r#""uuid":{},"#, string(u))).unwrap_or_default();
    format!(r#""{}":{{{uuid}"description":{},"retryable":false,"levels":[{}]}}"#, b.id, string(b.description), levels.join(","))
}

/// ClusterState.blocksXContentSingleProject: no global block; the blocks
/// of each blocked index.
fn blocks_xcontent(project: &Project) -> String {
    let mut indices = Vec::new();
    for (name, meta) in &project.indices {
        let mut blocks = meta.blocks();
        if blocks.is_empty() {
            continue;
        }
        blocks.sort_by_key(|b| b.id);
        let members: Vec<String> = blocks.iter().map(|b| block_xcontent(b, meta.block_uuid(b).as_deref())).collect();
        indices.push(format!("{}:{{{}}}", string(name), members.join(",")));
    }
    if indices.is_empty() {
        "{}".into()
    } else {
        format!(r#"{{"indices":{{{}}}}}"#, indices.join(","))
    }
}

/// The metadata section (Metadata.toXContentChunked, API context): the
/// whole metadata, or, when the request names indices, only those (with
/// the data streams they back and their other backing indices).
fn metadata_xcontent(
    node: &Node,
    view: &es_index::indices::StateView,
    project: &Project,
    filtered: Option<&[String]>,
    flat: bool,
    human: bool,
) -> Result<String, EsException> {
    let global = view.global.as_ref();
    let get = |k: &str| global.and_then(|g| g.get(k));
    let mut fields = Vec::new();
    let cluster_uuid = get("cluster_uuid").and_then(SmileValue::as_str).unwrap_or("_na_");
    fields.push(format!(r#""cluster_uuid":{}"#, string(cluster_uuid)));
    // buildResponse copies clusterUUIDCommitted only with the whole metadata
    let committed = filtered.is_none() && matches!(get("cluster_uuid_committed"), Some(SmileValue::Bool(true)));
    fields.push(format!(r#""cluster_uuid_committed":{committed}"#));
    let coordination = get("cluster_coordination").map(SmileValue::to_json).unwrap_or_else(|| serde_json::json!({}));
    fields.push(format!(r#""cluster_coordination":{}"#, json_value(&coordination)));

    let svc = node.indices_service()?;
    match filtered {
        None => {
            // ProjectMetadata.toXContentChunked: templates, indices, customs
            let mut templates = Vec::new();
            for (name, t) in svc.legacy_templates() {
                let t = t.map_err(|u| u.into_legacy_template_exception(&name))?;
                templates.push(format!("{}:{}", string(&name), legacy_template_with_types(&t, flat)));
            }
            fields.push(format!(r#""templates":{{{}}}"#, templates.join(",")));
            let names: Vec<String> = project.indices.keys().cloned().collect();
            fields.push(format!(r#""indices":{{{}}}"#, indices_xcontent(node, &names, flat)?.join(",")));
            for (name, v) in &view.project {
                match name.as_str() {
                    "templates" => {}
                    "component_template" => fields.push(component_templates_xcontent(svc, flat, human)?),
                    "index_template" => fields.push(index_templates_xcontent(svc, flat, human)?),
                    "data_stream" => fields.push(format!("{}:{}", string(name), json_value(&data_streams_api_form(v)))),
                    // Metadata.toXContentChunked reports the project's
                    // persistent tasks with the cluster's (combined), after
                    // the cluster customs
                    "persistent_tasks" => {}
                    _ => fields.push(format!("{}:{}", string(name), json_value(&v.to_json()))),
                }
            }
            // cluster customs exposed in the API context, as stored
            if let Some(SmileValue::Object(md)) = global {
                for (k, v) in md {
                    let known = [
                        "version",
                        "cluster_uuid",
                        "cluster_uuid_committed",
                        "cluster_coordination",
                        "projects",
                        "settings",
                        "hashes_of_consistent_settings",
                        "reserved_state",
                        "cluster_persistent_tasks",
                    ];
                    if k == es_index::desired_nodes::TYPE {
                        // DesiredNodesMetadata in the CLUSTER_STATE
                        // context: the nodes with their status
                        if let Some(d) = svc.latest_desired_nodes()? {
                            fields.push(format!(r#"{}:{{"latest":{}}}"#, string(k), crate::desired_nodes::desired_nodes_xcontent(&d, true, flat)));
                        }
                    } else if !known.contains(&k.as_str()) {
                        fields.push(format!("{}:{}", string(k), json_value(&v.to_json())));
                    }
                }
            }
            // PersistentTasksCustomMetadata.combine: the cluster's tasks
            // (with their assignments) and the project's, under one key
            let cluster_tasks = get(es_index::persistent_tasks::TYPE).is_some().then(|| svc.cluster_persistent_tasks()).transpose()?;
            let project_tasks = view.project.iter().find(|(k, _)| k == "persistent_tasks").map(|(_, v)| v.to_json());
            if let Some(combined) = combine_persistent_tasks(cluster_tasks.map(|t| t.api_json()), project_tasks) {
                fields.push(format!(r#""persistent_tasks":{}"#, json_value(&combined)));
            }
            let reserved = get("reserved_state").map(SmileValue::to_json).unwrap_or_else(|| serde_json::json!({}));
            fields.push(format!(r#""reserved_state":{}"#, json_value(&reserved)));
        }
        Some(names) => {
            // an empty project with the indices, their data streams and the
            // other backing indices of those
            let mut selected: Vec<String> = Vec::new();
            let mut streams: Vec<String> = Vec::new();
            for name in names {
                match project.indices.get(name).and_then(|m| m.data_stream.clone()) {
                    Some(ds) => {
                        if let Some(info) = project.data_streams.get(&ds) {
                            for i in &info.indices {
                                if !selected.contains(i) {
                                    selected.push(i.clone());
                                }
                            }
                        }
                        if !streams.contains(&ds) {
                            streams.push(ds);
                        }
                    }
                    None => {
                        if project.indices.contains_key(name) && !selected.contains(name) {
                            selected.push(name.clone());
                        }
                    }
                }
            }
            selected.sort();
            fields.push(r#""templates":{}"#.into());
            fields.push(format!(r#""indices":{{{}}}"#, indices_xcontent(node, &selected, flat)?.join(",")));
            fields.push(r#""index-graveyard":{"tombstones":[]}"#.into());
            if !streams.is_empty() {
                streams.sort();
                let stored = view.project.iter().find(|(k, _)| k == "data_stream").map(|(_, v)| data_streams_api_form(v));
                let defs = stored.as_ref().and_then(|v| v.get("data_stream"));
                let members: Vec<String> = streams
                    .iter()
                    .filter_map(|s| defs.and_then(|d| d.get(s)).map(|d| format!("{}:{}", string(s), json_value(d))))
                    .collect();
                fields.push(format!(r#""data_stream":{{"data_stream":{{{}}},"data_stream_aliases":{{}}}}"#, members.join(",")));
            }
            fields.push(r#""reserved_state":{}"#.into());
        }
    }
    Ok(format!("{{{}}}", fields.join(",")))
}

/// DataStreamMetadata in the API context: each data stream as stored, its
/// mappings (DataStream.toXContent, CONTEXT_MODE_API) uncompressed into a
/// map, left out when empty; each data stream alias's filters as maps
/// (DataStreamAlias.toXContent, not binary).
fn data_streams_api_form(custom: &SmileValue) -> Value {
    let mut out = custom.to_json();
    if let Some(Value::Object(aliases)) = out.get_mut("data_stream_aliases") {
        let parsed = es_index::gateway::data_stream_aliases(&Value::Object(
            [("data_stream_aliases".to_string(), Value::Object(aliases.clone()))].into_iter().collect(),
        ))
        .unwrap_or_default();
        for a in parsed {
            let Some(Value::Object(fields)) = aliases.get_mut(&a.name) else { continue };
            let filters: serde_json::Map<String, Value> =
                a.filters.iter().filter_map(|(ds, f)| serde_json::from_slice(f).ok().map(|v| (ds.clone(), v))).collect();
            fields.remove("filter");
            fields.insert("filters".into(), Value::Object(filters));
        }
    }
    let stored = custom.get("data_stream");
    if let Some(Value::Object(streams)) = out.get_mut("data_stream") {
        for (name, ds) in streams.iter_mut() {
            let Value::Object(fields) = ds else { continue };
            let Some(SmileValue::Binary(bytes)) = stored.and_then(|s| s.get(name)).and_then(|d| d.get("mappings")) else {
                continue;
            };
            let raw = if bytes.starts_with(es_codec::cluster_state::DEFLATE_HEADER) {
                es_codec::cluster_state::uncompress(bytes).unwrap_or_default()
            } else {
                bytes.clone()
            };
            match serde_json::from_slice::<Value>(&raw) {
                Ok(Value::Object(m)) if m.is_empty() => {
                    fields.remove("mappings");
                }
                Ok(m) => {
                    fields.insert("mappings".into(), m);
                }
                Err(_) => {}
            }
        }
    }
    out
}

/// ComponentTemplateMetadata.toXContentChunked
fn component_templates_xcontent(svc: &es_index::indices::IndicesService, flat: bool, human: bool) -> Result<String, EsException> {
    let mut members = Vec::new();
    for (name, v) in svc.component_templates() {
        let t = es_index::templates::ComponentTemplate::from_gateway(&v).map_err(|u| u.into_exception(&name))?;
        members.push(format!("{}:{}", string(&name), crate::templates::component_template_xcontent(&t, flat, human, false)));
    }
    Ok(format!(r#""component_template":{{"component_template":{{{}}}}}"#, members.join(",")))
}

/// ComposableIndexTemplateMetadata.toXContentChunked
/// (hide_registry_installed is no parameter of this API: never hidden)
fn index_templates_xcontent(svc: &es_index::indices::IndicesService, flat: bool, human: bool) -> Result<String, EsException> {
    let mut members = Vec::new();
    for (name, v) in svc.index_templates() {
        let t = es_index::index_templates::ComposableIndexTemplate::from_gateway(&v);
        t.modelled(&name)?;
        members.push(format!("{}:{}", string(&name), crate::templates::index_template_xcontent(&t, flat, human, false, false)));
    }
    Ok(format!(r#""index_template":{{"index_template":{{{}}}}}"#, members.join(",")))
}

/// IndexTemplateMetadata.Builder.toXContentWithTypes: the mapping keeps its
/// type (reduceEmptyMapping only drops an empty `_doc`).
fn legacy_template_with_types(t: &es_index::legacy_templates::IndexTemplateMetadata, flat: bool) -> String {
    let mut fields = vec![format!(r#""order":{}"#, t.order)];
    if let Some(v) = t.version {
        fields.push(format!(r#""version":{v}"#));
    }
    fields.push(format!(r#""index_patterns":[{}]"#, t.patterns.iter().map(|p| string(p)).collect::<Vec<_>>().join(",")));
    fields.push(format!(
        r#""settings":{{{}}}"#,
        crate::settings_xcontent::to_xcontent_nullable(t.settings.iter().map(|(k, v)| (k, v.as_ref())), flat)
    ));
    let mappings = match &t.mappings {
        Some(Value::Object(m)) if m.len() == 1 && m.get("_doc").is_some_and(|d| d.as_object().is_some_and(|o| o.is_empty())) => {
            "{}".to_string()
        }
        Some(m) => json_value(m),
        None => "{}".into(),
    };
    fields.push(format!(r#""mappings":{mappings}"#));
    let aliases: Vec<String> = t.aliases.iter().map(|(n, a)| crate::aliases::alias_xcontent(n, a)).collect();
    fields.push(format!(r#""aliases":{{{}}}"#, aliases.join(",")));
    format!("{{{}}}", fields.join(","))
}

/// The `name:{...}` members of the metadata's indices.
fn indices_xcontent(node: &Node, names: &[String], flat: bool) -> Result<Vec<String>, EsException> {
    let svc = node.indices_service()?;
    let mut out = Vec::new();
    for name in names {
        if let Some(index) = svc.get(name) {
            let md = index.metadata();
            let body = gateway_body(&md)?;
            let mapping = match &md.mapping {
                Some(bytes) => Some(serde_json::from_slice(bytes).map_err(|e| EsException::internal(e.to_string()))?),
                None => None,
            };
            out.push(format!("{}:{}", string(name), index_metadata_api(&body, mapping.as_ref(), flat)));
        } else if let Some(f) = svc.foreign().get(name) {
            out.push(format!("{}:{}", string(name), index_metadata_api(&f.metadata, f.mapping.as_ref(), flat)));
        }
    }
    Ok(out)
}

/// The GATEWAY-context body of an index's metadata (deduplicated mappings).
fn gateway_body(md: &IndexMetadata) -> Result<Value, EsException> {
    let doc = es_codec::smile::decode(&md.to_gateway_smile()).map_err(|e| EsException::internal(e.to_string()))?;
    doc.get(&md.name).cloned().ok_or_else(|| EsException::internal(format!("index metadata of [{}] without its body", md.name)))
}

/// IndexMetadata.Builder.toXContent in the API context, from the
/// GATEWAY-context body (the same members in the same order): settings
/// nested unless flat, the mapping as a map under its type (always
/// written, empty without a mapping), aliases by name, primary terms by
/// shard.
fn index_metadata_api(body: &Value, mapping: Option<&Value>, flat: bool) -> String {
    let mut fields = Vec::new();
    let Some(obj) = body.as_object() else {
        return "{}".into();
    };
    let has_mapping = obj.contains_key("mappings") || obj.contains_key("mappings_hash");
    for (k, v) in obj {
        match k.as_str() {
            "settings" => {
                let mut settings = Settings::new();
                if let Some(s) = v.as_object() {
                    for (sk, sv) in s {
                        let value = match sv {
                            Value::String(x) => SettingValue::Str(x.clone()),
                            Value::Array(items) => SettingValue::List(
                                items.iter().map(|i| i.as_str().map(str::to_string).unwrap_or_else(|| i.to_string())).collect(),
                            ),
                            other => SettingValue::Str(other.to_string()),
                        };
                        settings.insert(sk.clone(), value);
                    }
                }
                fields.push(format!(r#""settings":{{{}}}"#, to_xcontent(&settings, flat)));
                if !has_mapping {
                    fields.push(r#""mappings":{}"#.to_string());
                }
            }
            "mappings" | "mappings_hash" => {
                // the mapping source is `{"_doc":{...}}`: the type is the
                // root, its body the mapping, read back with
                // XContentHelper.convertToMap(ordered=false): every object
                // a HashMap
                let rendered = match mapping {
                    Some(Value::Object(m)) if m.len() == 1 => {
                        let (ty, inner) = m.iter().next().expect("one member");
                        format!("{{{}:{}}}", string(ty), json_value(&java_hash_ordered(inner)))
                    }
                    Some(m) => format!(r#"{{"_doc":{}}}"#, json_value(&java_hash_ordered(m))),
                    None => "{}".into(),
                };
                fields.push(format!(r#""mappings":{rendered}"#));
            }
            "aliases" => {
                let names: Vec<String> = v.as_object().map(|a| a.keys().map(|n| string(n)).collect()).unwrap_or_default();
                fields.push(format!(r#""aliases":[{}]"#, names.join(",")));
            }
            "primary_terms" => {
                let terms: Vec<String> = v
                    .as_array()
                    .map(|a| a.iter().enumerate().map(|(i, t)| format!(r#""{i}":{}"#, json_value(t))).collect())
                    .unwrap_or_default();
                fields.push(format!(r#""primary_terms":{{{}}}"#, terms.join(",")));
            }
            _ => fields.push(format!("{}:{}", string(k), json_value(v))),
        }
    }
    format!("{{{}}}", fields.join(","))
}

/// An index of the routing table: its primaries, started here, and its
/// unassigned replicas.
pub(crate) struct IndexRouting {
    pub(crate) name: String,
    node_id: String,
    /// the in-sync allocation id of each shard's primary
    pub(crate) primaries: Vec<String>,
    /// by shard, each replica copy in copy order
    pub(crate) copies: Vec<Vec<ReplicaCopy>>,
    /// the data nodes in RoutingNodes' iteration order
    node_order: std::sync::Arc<Vec<String>>,
    /// by shard: the primary's UnassignedInfo when it is not started
    unassigned_primaries: Vec<Option<UnassignedPrimary>>,
}

impl IndexRouting {
    pub(crate) fn started(&self, shard: usize) -> String {
        format!(
            r#"{{"state":"STARTED","primary":true,"node":{},"relocating_node":null,"shard":{shard},"index":{},"allocation_id":{{"id":{}}},"relocation_failure_info":{{"failed_attempts":0}}}}"#,
            string(&self.node_id),
            string(&self.name),
            string(&self.primaries[shard]),
        )
    }

    /// ShardRouting.toXContent of an unassigned replica (PeerRecoverySource)
    fn unassigned(&self, shard: usize, r: &UnassignedReplica) -> String {
        format!(
            r#"{{"state":"UNASSIGNED","primary":false,"node":null,"relocating_node":null,"shard":{shard},"index":{},"recovery_source":{{"type":"PEER"}},"recovery_priority":{},"unassigned_info":{{{}}},"relocation_failure_info":{{"failed_attempts":0}}}}"#,
            string(&self.name),
            string(r.priority),
            unassigned_info_fields(r),
        )
    }

    /// ShardRouting.toXContent of an unassigned primary
    fn unassigned_primary(&self, shard: usize, p: &UnassignedPrimary) -> String {
        let source = if p.existing_store {
            r#"{"type":"EXISTING_STORE","bootstrap_new_history_uuid":false}"#
        } else {
            r#"{"type":"EMPTY_STORE"}"#
        };
        // UnassignedInfo.toXContent
        let mut info = format!(
            r#""reason":{},"at":{}"#,
            string(p.reason),
            string(&crate::aggs::format_date_millis(p.at_millis))
        );
        if p.failed_attempts > 0 {
            info.push_str(&format!(r#","failed_attempts":{},"failed_nodes":[{}]"#, p.failed_attempts, string(&self.node_id)));
        }
        info.push_str(r#","delayed":false"#);
        if p.failed_attempts > 0 {
            info.push_str(&format!(r#","last_node":{}"#, string(&self.node_id)));
        }
        if let Some(details) = &p.details {
            info.push_str(&format!(r#","details":{}"#, string(details)));
        }
        info.push_str(&format!(r#","allocation_status":{}"#, string(p.allocation_status)));
        format!(
            r#"{{"state":"UNASSIGNED","primary":true,"node":null,"relocating_node":null,"shard":{shard},"index":{},"recovery_source":{source},"recovery_priority":{},"unassigned_info":{{{info}}},"relocation_failure_info":{{"failed_attempts":0}}}}"#,
            string(&self.name),
            string(p.priority),
        )
    }

    /// ShardRouting.toXContent of a replica assigned to another node
    fn assigned_replica(&self, shard: usize, a: &AssignedReplica) -> String {
        let mut out = format!(
            r#"{{"state":{},"primary":false,"node":{},"relocating_node":null,"shard":{shard},"index":{}"#,
            if a.started { r#""STARTED""# } else { r#""INITIALIZING""# },
            string(&a.node_id),
            string(&self.name),
        );
        if !a.started {
            if a.expected_shard_size != -1 {
                out.push_str(&format!(r#","expected_shard_size_in_bytes":{}"#, a.expected_shard_size));
            }
            out.push_str(r#","recovery_source":{"type":"PEER"}"#);
            if let Some(info) = &a.unassigned_info {
                out.push_str(&format!(r#","recovery_priority":{}"#, string(info.priority)));
            }
        }
        out.push_str(&format!(r#","allocation_id":{{"id":{}}}"#, string(&a.allocation_id)));
        if let Some(info) = a.unassigned_info.as_ref().filter(|_| !a.started) {
            out.push_str(&format!(r#","unassigned_info":{{{}}}"#, unassigned_info_fields(info)));
        }
        out.push_str(r#","relocation_failure_info":{"failed_attempts":0}}"#);
        out
    }

    /// The copies of `shard` the routing table lists: those on a node, node
    /// by node in RoutingNodes' order, then the unassigned ones (the
    /// primary first). Each is (on the node, the primary, its copy).
    pub(crate) fn ordered(&self, shard: usize) -> Vec<(Option<&str>, Option<&ReplicaCopy>)> {
        let copies = self.copies.get(shard).map(Vec::as_slice).unwrap_or_default();
        let mut out: Vec<(Option<&str>, Option<&ReplicaCopy>)> = Vec::new();
        let on = |node: &str| copies.iter().find(|c| c.assigned().is_some_and(|a| a.node_id == node));
        let mut placed = Vec::new();
        for node in self.node_order.iter() {
            if *node == self.node_id && self.primary_started(shard) {
                out.push((Some(node.as_str()), None));
            } else if let Some(c) = on(node) {
                placed.push(c as *const ReplicaCopy);
                out.push((Some(node.as_str()), Some(c)));
            }
        }
        // copies on nodes no longer listed
        for c in copies.iter().filter(|c| c.assigned().is_some() && !placed.contains(&(*c as *const ReplicaCopy))) {
            out.push((c.assigned().map(|a| a.node_id.as_str()), Some(c)));
        }
        if !self.node_order.contains(&self.node_id) && self.primary_started(shard) {
            out.insert(0, (Some(self.node_id.as_str()), None));
        }
        if !self.primary_started(shard) {
            out.push((None, None));
        }
        out.extend(copies.iter().filter(|c| c.unassigned().is_some()).map(|c| (None, Some(c))));
        out
    }

    /// ShardRouting.toXContent of a copy of `ordered`
    pub(crate) fn copy_xcontent(&self, shard: usize, copy: Option<&ReplicaCopy>) -> String {
        match copy {
            None => self.primary(shard),
            Some(ReplicaCopy::Assigned(a)) => self.assigned_replica(shard, a),
            Some(ReplicaCopy::Unassigned(u)) => self.unassigned(shard, u),
        }
    }

    /// The primary of `shard`: started here, or unassigned.
    fn primary(&self, shard: usize) -> String {
        match self.unassigned_primaries.get(shard).and_then(Option::as_ref) {
            Some(p) => self.unassigned_primary(shard, p),
            None => self.started(shard),
        }
    }

    pub(crate) fn primary_started(&self, shard: usize) -> bool {
        self.unassigned_primaries.get(shard).is_none_or(Option::is_none)
    }

    /// ClusterState.indexRoutingTableXContent
    fn table_xcontent(&self) -> String {
        let shards: Vec<String> = (0..self.primaries.len())
            .map(|s| {
                let copies: Vec<String> = self.ordered(s).into_iter().map(|(_, c)| self.copy_xcontent(s, c)).collect();
                format!(r#""{s}":[{}]"#, copies.join(","))
            })
            .collect();
        format!(r#"{}:{{"shards":{{{}}}}}"#, string(&self.name), shards.join(","))
    }

    fn unassigned_xcontent(&self) -> Vec<String> {
        (0..self.primaries.len())
            .flat_map(|s| {
                self.ordered(s).into_iter().filter(|(n, _)| n.is_none()).map(move |(_, c)| self.copy_xcontent(s, c))
            })
            .collect()
    }

    /// The copies on `node`, shard by shard
    fn assigned_xcontent(&self, node: &str) -> Vec<String> {
        (0..self.primaries.len())
            .flat_map(|s| {
                self.ordered(s).into_iter().filter(|(n, _)| *n == Some(node)).map(move |(_, c)| self.copy_xcontent(s, c))
            })
            .collect()
    }
}

/// UnassignedInfo.toXContent of a replica copy, its fields. The details
/// are the message, then the failure's class and message (Elasticsearch
/// adds its Java stack trace: DIVERGENCES D-0141).
pub(crate) fn unassigned_info_fields(r: &UnassignedReplica) -> String {
    // UnassignedInfo.DATE_TIME_FORMATTER: date_optional_time, UTC
    let mut out = format!(r#""reason":{},"at":{}"#, string(r.reason), string(&crate::aggs::format_date_millis(r.at_millis)));
    if r.failed_allocations > 0 {
        out.push_str(&format!(r#","failed_attempts":{}"#, r.failed_allocations));
    }
    if !r.failed_node_ids.is_empty() {
        let ids: Vec<String> = r.failed_node_ids.iter().map(|n| string(n)).collect();
        out.push_str(&format!(r#","failed_nodes":[{}]"#, ids.join(",")));
    }
    out.push_str(&format!(r#","delayed":{}"#, r.delayed));
    if let Some(last) = &r.last_node {
        out.push_str(&format!(r#","last_node":{}"#, string(last)));
    }
    if let Some(details) = unassigned_details(r) {
        out.push_str(&format!(r#","details":{}"#, string(&details)));
    }
    out.push_str(&format!(r#","allocation_status":{}"#, string(r.allocation_status)));
    out
}

/// UnassignedInfo.details, without the failure's stack trace
pub(crate) fn unassigned_details(r: &UnassignedReplica) -> Option<String> {
    let message = r.message.as_ref()?;
    Some(match &r.failure {
        Some(f) => format!("{message}, failure {f}"),
        None => message.clone(),
    })
}

/// The ids of the cluster's data nodes (this one and the data nodes that
/// joined it) in the order RoutingNodes iterates them: a HashMap sized by
/// Maps.newMapWithExpectedSize
pub(crate) fn data_node_order(node: &Node) -> Vec<String> {
    // DiscoveryNodeRole.canContainData
    let is_data = |r: &str| r == "data" || r.starts_with("data_");
    let mut ids: Vec<String> = Vec::new();
    if node.local.roles.iter().any(|r| is_data(r)) {
        ids.push(node.local.id.clone());
    }
    ids.extend(
        crate::node_fanout::followers(node)
            .into_iter()
            .filter(|(n, _)| n.roles.iter().any(|r| is_data(r)))
            .map(|(n, _)| n.id),
    );
    let keys: Vec<&str> = ids.iter().map(String::as_str).collect();
    core_codec_lucene::java_hash::expected_size_map_order(&keys).into_iter().map(|i| ids[i].clone()).collect()
}

/// The routing table's indices (all, or those the request names), in name
/// order.
pub(crate) fn routing_entries(node: &Node, project: &Project, filtered: Option<&[String]>) -> Result<Vec<IndexRouting>, EsException> {
    let svc = node.indices_service()?;
    let mut names: Vec<String> = match filtered {
        Some(f) => f.iter().filter(|n| project.indices.contains_key(*n)).cloned().collect(),
        None => project.indices.keys().cloned().collect(),
    };
    names.sort();
    names.dedup();
    let node_order = std::sync::Arc::new(data_node_order(node));
    let mut out = Vec::new();
    for name in names {
        let mut unassigned_primaries = Vec::new();
        let mut primary_ids: Option<Vec<String>> = None;
        let (in_sync, copies): (Value, Vec<Vec<ReplicaCopy>>) = if let Some(index) = svc.get(&name) {
            primary_ids = Some(index.primary_allocation_ids());
            unassigned_primaries = index.unassigned_primaries();
            let md = index.metadata();
            let in_sync = serde_json::to_value(
                md.in_sync_allocations
                    .iter()
                    .map(|(k, v)| (k.to_string(), Value::from(v.clone())))
                    .collect::<serde_json::Map<String, Value>>(),
            )
            .unwrap_or(Value::Null);
            (in_sync, index.replica_copies())
        } else if let Some(f) = svc.foreign().get(&name) {
            let replicas = f
                .metadata
                .pointer("/settings/index.number_of_replicas")
                .and_then(Value::as_str)
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(1);
            // an index of the recovered state this node serves read-only
            let recovered =
                UnassignedReplica::at("CLUSTER_RECOVERED", node.local.start_millis, "UNASSIGNED_UNEXPECTED");
            let shards = f
                .metadata
                .pointer("/settings/index.number_of_shards")
                .and_then(Value::as_str)
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(1);
            let copies = vec![vec![ReplicaCopy::Unassigned(recovered); replicas]; shards];
            (f.metadata.get("in_sync_allocations").cloned().unwrap_or(Value::Null), copies)
        } else {
            continue;
        };
        let shards = project.indices.get(&name).map(|m| m.settings.get("index.number_of_shards")).and_then(|v| match v {
            Some(SettingValue::Str(s)) => s.parse::<usize>().ok(),
            _ => None,
        });
        let shards = shards.unwrap_or(1);
        let primaries = primary_ids.unwrap_or_else(|| (0..shards)
            .map(|s| {
                in_sync
                    .get(s.to_string())
                    .and_then(Value::as_array)
                    .and_then(|ids| ids.first())
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string()
            })
            .collect());
        out.push(IndexRouting {
            name,
            node_id: node.local.id.clone(),
            primaries,
            copies,
            node_order: node_order.clone(),
            unassigned_primaries,
        });
    }
    Ok(out)
}

/// The parts of the cluster state a transport request asks for, shaped
/// as TransportClusterStateAction.buildResponse shapes them: the metadata
/// (the whole of it less the customs outside the API context, or the
/// version and the requested indices, or with metadata not asked for the
/// cluster UUID and coordination metadata only), the routing table of the
/// requested indices or of all, and every block.
/// IndicesOptions as a transport request carries them; the views,
/// datasets and cross-project modes are refused.
pub(crate) fn indices_options_from_wire(o: &es_transport::search::IndicesOptions) -> Result<IndicesOptions, EsException> {
    if o.resolve_views || o.resolve_datasets || o.resolve_cross_project {
        return Err(EsException::not_supported(
            "the views, datasets and cross-project modes of indices options over the transport protocol are not supported yet",
        ));
    }
    Ok(IndicesOptions {
        ignore_unavailable: o.ignore_unavailable,
        match_open: o.match_open,
        match_closed: o.match_closed,
        include_hidden: o.include_hidden,
        allow_no_indices: o.allow_no_indices,
        allow_alias_to_multiple_indices: o.allow_alias_to_multiple_indices,
        allow_closed_indices: o.allow_closed_indices,
        allow_selectors: o.allow_selectors,
        include_failure_indices: o.include_failure_indices,
        ignore_throttled: o.ignore_throttled,
        ignore_aliases: o.ignore_aliases,
    })
}

pub(crate) fn transport_parts(
    node: &Node,
    request: &es_transport::cluster_state::RemoteClusterStateRequest,
    cluster_uuid: &str,
    coordination: es_transport::cluster_state::Coordination,
) -> Result<TransportParts, EsException> {
    let mut parts = TransportParts {
        metadata: es_transport::cluster_state::bare_metadata(cluster_uuid, coordination),
        routing: Vec::new(),
        blocks: Default::default(),
    };
    if !(request.metadata || request.routing_table || request.blocks) {
        return Ok(parts);
    }
    let options = indices_options_from_wire(&request.indices_options)?;
    let svc = node.indices_service()?;
    let view = svc.state_view();
    let project = Project::from_node(node)?;
    let filtered: Option<Vec<String>> = if request.indices.is_empty() {
        None
    } else {
        Some(concrete_index_names(&project, options, true, &request.indices)?)
    };
    if request.metadata {
        let md = &mut parts.metadata;
        md.version = view.global.as_ref().and_then(|g| g.get("version")).and_then(SmileValue::as_i64).unwrap_or(0);
        let names: Vec<String> = match &filtered {
            Some(names) => {
                // the indices, and for a data stream's index the data stream
                // with all its backing indices
                let mut selected: Vec<String> = Vec::new();
                let mut streams: Vec<String> = Vec::new();
                for name in names {
                    match project.indices.get(name).and_then(|m| m.data_stream.clone()) {
                        Some(ds) => {
                            if let Some(info) = project.data_streams.get(&ds) {
                                for i in &info.indices {
                                    if !selected.contains(i) {
                                        selected.push(i.clone());
                                    }
                                }
                            }
                            if !streams.contains(&ds) {
                                streams.push(ds);
                            }
                        }
                        None => {
                            if project.indices.contains_key(name) && !selected.contains(name) {
                                selected.push(name.clone());
                            }
                        }
                    }
                }
                selected.sort();
                if !streams.is_empty() {
                    let stored = view.project.iter().find(|(k, _)| k == "data_stream").map(|(_, v)| v);
                    let (all, _) = match stored {
                        Some(custom) => wire_data_streams(custom, &svc.data_streams()?)?,
                        None => (Vec::new(), Vec::new()),
                    };
                    let chosen = all.into_iter().filter(|d| streams.contains(&d.name)).collect();
                    md.project.customs.push(es_transport::metadata::ProjectCustom::DataStreams(chosen, Vec::new()));
                }
                selected
            }
            None => {
                whole_metadata(node, &view, md)?;
                project.indices.keys().cloned().collect()
            }
        };
        // ProjectMetadata's customs map (a HashMap) iterates in the order
        // of their names' hashes
        let order = {
            let names: Vec<&str> = md.project.customs.iter().map(|c| c.name()).collect();
            core_codec_lucene::java_hash::hash_map_order(&names)
        };
        let mut customs: Vec<Option<es_transport::metadata::ProjectCustom>> = std::mem::take(&mut md.project.customs).into_iter().map(Some).collect();
        md.project.customs = order.into_iter().map(|i| customs[i].take().expect("each custom once")).collect();
        for name in &names {
            if !project.indices.contains_key(name) {
                continue;
            }
            match svc.get(name) {
                Some(index) => md.project.indices.push(index.metadata()),
                None => {
                    return Err(EsException::not_supported(format!(
                        "the metadata of [{name}], an index this node does not serve, over the transport protocol is not supported yet"
                    )))
                }
            }
        }
    }
    if request.routing_table {
        for r in routing_entries(node, &project, filtered.as_deref())? {
            let uuid = project.indices.get(&r.name).map(|m| m.uuid.clone()).unwrap_or_default();
            parts.routing.push(r.to_wire(uuid));
        }
    }
    if request.blocks {
        let mut indices = Vec::new();
        for (name, meta) in &project.indices {
            let mut blocks = meta.blocks();
            if blocks.is_empty() {
                continue;
            }
            blocks.sort_by_key(|b| b.id);
            let wire = blocks
                .into_iter()
                .map(|b| es_transport::blocks::WireBlock { uuid: meta.block_uuid(b), ..es_transport::blocks::WireBlock::of_index_block(b) })
                .collect();
            indices.push((name.clone(), wire));
        }
        if !indices.is_empty() {
            parts.blocks.projects.push((
                "default".to_string(),
                es_transport::blocks::ProjectBlocks { indices, project_global: Vec::new() },
            ));
        }
    }
    Ok(parts)
}

/// The data_stream custom as stored (DataStream.toXContent in the
/// gateway context, mappings binary) read into its wire form; the flat
/// settings come from es-index's reading of the same custom. A field this
/// node does not know is refused.
fn wire_data_streams(
    custom: &SmileValue,
    parsed: &es_index::gateway::DataStreams,
) -> Result<(Vec<es_transport::data_stream_metadata::DataStream>, Vec<es_transport::data_stream_metadata::DataStreamAlias>), EsException> {
    use es_index::lifecycle_template::{DownsamplingRound, SamplingMethod};
    use es_index::rollover::TimeValue;
    use es_transport::data_stream_metadata::{AutoShardingEvent, DataStream, DataStreamAlias, FailureStore, Lifecycle};
    let bad = |name: &str, what: &str| EsException::internal(format!("data stream [{name}]: unreadable [{what}]"));
    let unknown = |name: &str, field: &str| {
        EsException::not_supported(format!("the data stream [{name}] holds [{field}], which the transport protocol does not support yet"))
    };
    let lifecycle = |name: &str, v: &Value| -> Result<Lifecycle, EsException> {
        let Value::Object(f) = v else { return Err(bad(name, "lifecycle")) };
        for k in f.keys() {
            if !["enabled", "data_retention", "downsampling", "downsampling_method", "frozen_after"].contains(&k.as_str()) {
                return Err(unknown(name, &format!("lifecycle.{k}")));
            }
        }
        let time = |k: &str| -> Result<Option<TimeValue>, EsException> {
            match f.get(k) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(t)) => Ok(Some(TimeValue::parse(t, k)?)),
                Some(_) => Err(bad(name, k)),
            }
        };
        let downsampling = match f.get("downsampling") {
            None | Some(Value::Null) => None,
            Some(Value::Array(rounds)) => Some(
                rounds
                    .iter()
                    .map(|r| {
                        let after = r.get("after").and_then(Value::as_str).ok_or_else(|| bad(name, "downsampling"))?;
                        let interval = r.get("fixed_interval").and_then(Value::as_str).ok_or_else(|| bad(name, "downsampling"))?;
                        DownsamplingRound::new(TimeValue::parse(after, "after")?, interval.to_string())
                    })
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            Some(_) => return Err(bad(name, "downsampling")),
        };
        Ok(Lifecycle {
            enabled: f.get("enabled").and_then(Value::as_bool).unwrap_or(true),
            data_retention: time("data_retention")?,
            downsampling,
            downsampling_method: match f.get("downsampling_method").and_then(Value::as_str) {
                Some(m) => Some(SamplingMethod::from_label(m)?),
                None => None,
            },
            frozen_after: time("frozen_after")?,
        })
    };
    let auto_sharding = |name: &str, v: Option<&Value>| -> Result<Option<AutoShardingEvent>, EsException> {
        let Some(v) = v else { return Ok(None) };
        Ok(Some(AutoShardingEvent {
            trigger_index_name: v.get("trigger_index_name").and_then(Value::as_str).ok_or_else(|| bad(name, "auto_sharding"))?.to_string(),
            target_number_of_shards: v.get("target_number_of_shards").and_then(Value::as_i64).ok_or_else(|| bad(name, "auto_sharding"))? as i32,
            timestamp_millis: v.get("event_time_millis").and_then(Value::as_i64).ok_or_else(|| bad(name, "auto_sharding"))?,
        }))
    };
    let indices = |name: &str, v: Option<&Value>| -> Result<Vec<es_transport::routing_table::Index>, EsException> {
        let mut out = Vec::new();
        for i in v.and_then(Value::as_array).into_iter().flatten() {
            let s = |k: &str| i.get(k).and_then(Value::as_str).map(str::to_string).ok_or_else(|| bad(name, "indices"));
            out.push(es_transport::routing_table::Index { name: s("index_name")?, uuid: s("index_uuid")? });
        }
        Ok(out)
    };
    let known = [
        "name",
        "timestamp_field",
        "indices",
        "generation",
        "_meta",
        "hidden",
        "replicated",
        "system",
        "allow_custom_routing",
        "failure_indices",
        "failure_rollover_on_write",
        "failure_auto_sharding",
        "options",
        "index_mode",
        "lifecycle",
        "rollover_on_write",
        "auto_sharding",
        "settings",
        "mappings",
    ];
    let mut streams = Vec::new();
    let stored = custom.get("data_stream");
    if let Some(SmileValue::Object(entries)) = stored {
        for (name, ds) in entries {
            let json = ds.to_json();
            let Value::Object(f) = &json else { return Err(bad(name, "data stream")) };
            if let Some(k) = f.keys().find(|k| !known.contains(&k.as_str())) {
                return Err(unknown(name, k));
            }
            let b = |k: &str| f.get(k).and_then(Value::as_bool).unwrap_or(false);
            let info = parsed.streams.iter().find(|s| &s.name == name).ok_or_else(|| bad(name, "data stream"))?;
            let mut settings = std::collections::BTreeMap::new();
            for (k, v) in &info.settings {
                match v {
                    Some(v) => {
                        settings.insert(k.clone(), v.clone());
                    }
                    None => return Err(bad(name, "settings")),
                }
            }
            let (mappings, mappings_compressed) = match ds.get("mappings") {
                Some(SmileValue::Binary(bytes)) if bytes.starts_with(es_codec::cluster_state::DEFLATE_HEADER) => {
                    (es_codec::cluster_state::uncompress(bytes).map_err(|_| bad(name, "mappings"))?, bytes.clone())
                }
                Some(SmileValue::Binary(bytes)) => (bytes.clone(), bytes.clone()),
                Some(_) => return Err(bad(name, "mappings")),
                // ComposableIndexTemplate.EMPTY_MAPPINGS
                None => (b"{}".to_vec(), es_codec::index_metadata::compress(b"{}")),
            };
            let failure_store = match f.get("options").and_then(|o| o.get("failure_store")) {
                None | Some(Value::Null) => None,
                Some(Value::Object(fs)) => {
                    if let Some(k) = fs.keys().find(|k| !["enabled", "lifecycle"].contains(&k.as_str())) {
                        return Err(unknown(name, &format!("options.failure_store.{k}")));
                    }
                    Some(FailureStore {
                        enabled: fs.get("enabled").and_then(Value::as_bool),
                        lifecycle: match fs.get("lifecycle") {
                            Some(l) => Some(lifecycle(name, l)?),
                            None => None,
                        },
                    })
                }
                Some(_) => return Err(bad(name, "options")),
            };
            streams.push(DataStream {
                name: name.clone(),
                indices: indices(name, f.get("indices"))?,
                generation: f.get("generation").and_then(Value::as_i64).ok_or_else(|| bad(name, "generation"))?,
                metadata: f.get("_meta").filter(|m| !m.is_null()).cloned(),
                hidden: b("hidden"),
                replicated: b("replicated"),
                system: b("system"),
                allow_custom_routing: b("allow_custom_routing"),
                index_mode: f.get("index_mode").and_then(Value::as_str).map(str::to_string),
                lifecycle: match f.get("lifecycle") {
                    Some(l) => Some(lifecycle(name, l)?),
                    None => None,
                },
                failure_indices: indices(name, f.get("failure_indices"))?,
                rollover_on_write: b("rollover_on_write"),
                auto_sharding: auto_sharding(name, f.get("auto_sharding"))?,
                failure_rollover_on_write: b("failure_rollover_on_write"),
                failure_auto_sharding: auto_sharding(name, f.get("failure_auto_sharding"))?,
                failure_store,
                settings,
                mappings,
                mappings_compressed,
            });
        }
    }
    let aliases = parsed
        .aliases
        .iter()
        .map(|a| DataStreamAlias {
            name: a.name.clone(),
            data_streams: a.data_streams.clone(),
            write_data_stream: a.write_data_stream.clone(),
            filters: a.filters.clone(),
        })
        .collect();
    Ok((streams, aliases))
}

/// What transport_parts gives the state response
pub(crate) struct TransportParts {
    pub metadata: es_transport::metadata::Metadata,
    pub routing: Vec<es_transport::routing_table::IndexRoutingTable>,
    pub blocks: es_transport::blocks::ClusterBlocks,
}

/// The cluster-wide part of the whole metadata and the default project's
/// legacy templates and customs (its indices are added by the caller).
/// A custom this node does not model on the wire yet is refused by name.
fn whole_metadata(
    node: &Node,
    view: &es_index::indices::StateView,
    md: &mut es_transport::metadata::Metadata,
) -> Result<(), EsException> {
    use es_transport::metadata::{LegacyTemplate, Pipeline, ProjectCustom, Repository, StoredScript, Tombstone};
    let svc = node.indices_service()?;
    let global = view.global.as_ref();
    let get = |k: &str| global.and_then(|g| g.get(k));
    md.cluster_uuid_committed = matches!(get("cluster_uuid_committed"), Some(SmileValue::Bool(true)));
    let settings = svc.cluster_settings();
    md.persistent_settings = settings.persistent;
    md.transient_settings = settings.transient;
    if let Some(Value::Object(hashes)) = get("hashes_of_consistent_settings").map(SmileValue::to_json) {
        for (k, v) in hashes {
            let Value::String(v) = v else {
                return Err(EsException::internal(format!("the hash of the consistent setting [{k}] is not a string")));
            };
            md.hashes_of_consistent_settings.push((k, v));
        }
    }
    let mut refused = Vec::new();
    if let Some(SmileValue::Object(fields)) = global {
        for (k, v) in fields {
            let known = ["version", "cluster_uuid", "cluster_uuid_committed", "cluster_coordination", "projects", "settings", "hashes_of_consistent_settings"];
            let empty = matches!(v, SmileValue::Object(o) if o.is_empty());
            if k == es_index::desired_nodes::TYPE {
                if let Some(d) = svc.latest_desired_nodes()? {
                    md.cluster_customs.push(es_transport::metadata::ClusterCustom::DesiredNodes(d));
                }
            } else if k == es_index::persistent_tasks::TYPE {
                // with their assignments, as the live state holds them
                md.cluster_customs.push(es_transport::metadata::ClusterCustom::PersistentTasks(svc.cluster_persistent_tasks()?));
            } else if !known.contains(&k.as_str()) && !(k == "reserved_state" && empty) {
                refused.push(k.clone());
            }
        }
    }
    for (name, t) in svc.legacy_templates() {
        let t = t.map_err(|u| u.into_legacy_template_exception(&name))?;
        let mappings = match &t.mappings {
            Some(Value::Object(m)) if m.len() == 1 => {
                let ty = m.keys().next().expect("one key").clone();
                vec![(ty, serde_json::to_vec(t.mappings.as_ref().expect("a mapping")).expect("JSON serializes"))]
            }
            Some(_) => return Err(EsException::internal(format!("the mapping of the legacy template [{name}] has no single type"))),
            None => Vec::new(),
        };
        md.project.templates.push(LegacyTemplate {
            name,
            order: t.order,
            patterns: t.patterns,
            settings: t.settings,
            mappings,
            aliases: t.aliases,
            version: t.version,
        });
    }
    // ProjectMetadata.Builder holds an index graveyard from the start
    let mut graveyard = Vec::new();
    for (name, v) in &view.project {
        match name.as_str() {
            "templates" => {}
            "index-graveyard" => {
                let json = v.to_json();
                for t in json.get("tombstones").and_then(Value::as_array).into_iter().flatten() {
                    let index = t.get("index");
                    let s = |k: &str| index.and_then(|i| i.get(k)).and_then(Value::as_str).map(str::to_string);
                    match (s("index_name"), s("index_uuid"), t.get("delete_date_in_millis").and_then(Value::as_i64)) {
                        (Some(name), Some(uuid), Some(at)) => graveyard.push(Tombstone {
                            index: es_transport::routing_table::Index { name, uuid },
                            delete_date_millis: at,
                        }),
                        _ => return Err(EsException::internal(format!("an index tombstone that does not parse: {t}"))),
                    }
                }
            }
            "ingest" => {
                let pipelines = svc.ingest_pipelines().unwrap_or_default();
                md.project.customs.push(ProjectCustom::Ingest(
                    pipelines
                        .into_iter()
                        .map(|p| Pipeline { id: p.id, config: crate::remote_search::json_generic(&Value::Object(p.config)) })
                        .collect(),
                ));
            }
            "stored_scripts" => {
                md.project.customs.push(ProjectCustom::StoredScripts(
                    svc.stored_scripts()
                        .into_iter()
                        .map(|(id, s)| StoredScript { id, lang: s.lang, source: s.source, options: s.options })
                        .collect(),
                ));
            }
            "component_template" => {
                let mut templates = Vec::new();
                for (name, t) in svc.templates().components {
                    let t = t.map_err(|u| u.into_exception(&name))?;
                    templates.push((name, t));
                }
                md.project.customs.push(ProjectCustom::ComponentTemplates(templates));
            }
            "index_template" => {
                let mut templates = Vec::new();
                for (name, t) in svc.templates().index {
                    t.modelled(&name)?;
                    templates.push((name, t));
                }
                md.project.customs.push(ProjectCustom::IndexTemplates(templates));
            }
            "streams" => {
                let m = svc.streams_metadata();
                md.project.customs.push(ProjectCustom::Streams {
                    logs_enabled: m.logs_enabled,
                    logs_ecs_enabled: m.logs_ecs_enabled,
                    logs_otel_enabled: m.logs_otel_enabled,
                });
            }
            "data_stream" => {
                let (streams, aliases) = wire_data_streams(v, &svc.data_streams()?)?;
                md.project.customs.push(ProjectCustom::DataStreams(streams, aliases));
            }
            "repositories" => {
                md.project.customs.push(ProjectCustom::Repositories(
                    svc.repositories()?
                        .into_iter()
                        .map(|r| Repository {
                            name: r.name,
                            uuid: r.uuid,
                            repo_type: r.repo_type,
                            settings: r.settings,
                            generation: r.generation,
                            pending_generation: r.pending_generation,
                        })
                        .collect(),
                ));
            }
            other => refused.push(other.to_string()),
        }
    }
    md.project.customs.retain(|c| !matches!(c, ProjectCustom::IndexGraveyard(_)));
    md.project.customs.insert(0, ProjectCustom::IndexGraveyard(graveyard));
    if !refused.is_empty() {
        return Err(EsException::not_supported(format!(
            "the metadata customs [{}] over the transport protocol are not supported yet",
            refused.join(", ")
        )));
    }
    Ok(())
}

/// The routing table this node publishes, in its wire form
pub(crate) fn wire_routing_tables(node: &Node) -> Result<Vec<es_transport::routing_table::IndexRoutingTable>, EsException> {
    let project = Project::from_node(node)?;
    Ok(routing_entries(node, &project, None)?
        .into_iter()
        .map(|r| {
            let uuid = project.indices.get(&r.name).map(|m| m.uuid.clone()).unwrap_or_default();
            r.to_wire(uuid)
        })
        .collect())
}

/// UnassignedInfo of a replica copy as the transport protocol carries it,
/// without the failure's exception (DIVERGENCES D-0141)
fn wire_unassigned_info(r: &UnassignedReplica) -> es_transport::routing_table::UnassignedInfo {
    es_transport::routing_table::UnassignedInfo {
        reason: r.reason,
        at_millis: r.at_millis,
        delayed: r.delayed,
        message: r.message.clone(),
        failure: None,
        failed_allocations: r.failed_allocations as i32,
        last_allocation_status: r.allocation_status,
        failed_node_ids: r.failed_node_ids.clone(),
        last_allocated_node_id: r.last_node.clone(),
    }
}

impl IndexRouting {
    /// The index's routing table as the transport protocol carries it: each
    /// shard's primary, then its replicas.
    fn to_wire(&self, uuid: String) -> es_transport::routing_table::IndexRoutingTable {
        use es_transport::routing_table::{IndexRoutingTable, RecoverySource, Role, ShardRouting, ShardState, UnassignedInfo};
        let unassigned = |primary: bool, reason: &'static str, at_millis: i64, priority: &'static str, source: RecoverySource| ShardRouting {
            current_node_id: None,
            relocating_node_id: None,
            primary,
            state: ShardState::Unassigned,
            recovery_source: Some(source),
            recovery_priority: Some(priority),
            unassigned_info: Some(UnassignedInfo {
                reason,
                at_millis,
                delayed: false,
                message: None,
                failure: None,
                failed_allocations: 0,
                last_allocation_status: "no_attempt",
                failed_node_ids: Vec::new(),
                last_allocated_node_id: None,
            }),
            failed_relocations: 0,
            allocation_id: None,
            expected_shard_size: -1,
            role: Role::Default,
        };
        let shards = (0..self.primaries.len())
            .map(|s| {
                let primary = match self.unassigned_primaries.get(s).and_then(Option::as_ref) {
                    None => ShardRouting {
                        current_node_id: Some(self.node_id.clone()),
                        relocating_node_id: None,
                        primary: true,
                        state: ShardState::Started,
                        recovery_source: None,
                        recovery_priority: None,
                        unassigned_info: None,
                        failed_relocations: 0,
                        allocation_id: Some((self.primaries[s].clone(), None)),
                        expected_shard_size: -1,
                        role: Role::Default,
                    },
                    Some(p) => {
                        let source = if p.existing_store {
                            RecoverySource::ExistingStore { bootstrap_new_history_uuid: false }
                        } else {
                            RecoverySource::EmptyStore
                        };
                        let mut copy = unassigned(true, p.reason, p.at_millis, p.priority, source);
                        if let Some(info) = copy.unassigned_info.as_mut() {
                            info.message = p.details.clone();
                            info.failed_allocations = p.failed_attempts as i32;
                            info.last_allocation_status = p.allocation_status;
                            if p.failed_attempts > 0 {
                                info.failed_node_ids = vec![self.node_id.clone()];
                                info.last_allocated_node_id = Some(self.node_id.clone());
                            }
                        }
                        copy
                    }
                };
                self.ordered(s)
                    .into_iter()
                    .map(|(_, copy)| match copy {
                        None => primary.clone(),
                        Some(ReplicaCopy::Unassigned(r)) => {
                            let mut copy = unassigned(false, r.reason, r.at_millis, r.priority, RecoverySource::Peer);
                            copy.unassigned_info = Some(wire_unassigned_info(r));
                            copy
                        }
                        Some(ReplicaCopy::Assigned(a)) => {
                            let initializing = !a.started;
                            let info = a.unassigned_info.as_ref().filter(|_| initializing);
                            ShardRouting {
                                current_node_id: Some(a.node_id.clone()),
                                relocating_node_id: None,
                                primary: false,
                                state: if a.started { ShardState::Started } else { ShardState::Initializing },
                                recovery_source: initializing.then_some(RecoverySource::Peer),
                                recovery_priority: info.map(|i| i.priority),
                                unassigned_info: info.map(wire_unassigned_info),
                                failed_relocations: 0,
                                allocation_id: Some((a.allocation_id.clone(), None)),
                                expected_shard_size: if a.started { -1 } else { a.expected_shard_size },
                                role: Role::Default,
                            }
                        }
                    })
                    .collect()
            })
            .collect();
        IndexRoutingTable { index: es_transport::routing_table::Index { name: self.name.clone(), uuid }, shards }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metrics_parse_leniently() {
        assert_eq!(Metric::parse_string("nodes,bogus,blocks"), vec![Metric::Nodes, Metric::Blocks]);
        assert_eq!(Metric::parse_string("nodes,_all").len(), 8);
        assert!(Metric::parse_string("").is_empty());
    }

    #[test]
    fn index_metadata_renders_in_the_api_context() {
        let body = serde_json::json!({
            "version": 3, "settings": {"index.number_of_shards": "2", "index.uuid": "u"},
            "mappings_hash": "h", "aliases": {"a1": {}, "a2": {"is_write_index": true}},
            "primary_terms": [1, 2], "system": false
        });
        let mapping = serde_json::json!({"_doc": {"properties": {"f": {"type": "keyword"}}}});
        assert_eq!(
            index_metadata_api(&body, Some(&mapping), false),
            r#"{"version":3,"settings":{"index":{"number_of_shards":"2","uuid":"u"}},"mappings":{"_doc":{"properties":{"f":{"type":"keyword"}}}},"aliases":["a1","a2"],"primary_terms":{"0":1,"1":2},"system":false}"#
        );
        let no_mapping = serde_json::json!({
            "version": 3, "settings": {"index.number_of_shards": "2", "index.uuid": "u"},
            "aliases": {"a1": {}, "a2": {"is_write_index": true}}, "primary_terms": [1, 2], "system": false
        });
        let flat = index_metadata_api(&no_mapping, None, true);
        assert!(flat
            .contains(r#""settings":{"index.number_of_shards":"2","index.uuid":"u"},"mappings":{},"aliases""#), "{flat}");
        // a HashMap puts ignore_above before type
        let dynamic = serde_json::json!({"_doc": {"properties": {"f": {"type": "keyword", "ignore_above": 256}}}});
        assert!(index_metadata_api(&body, Some(&dynamic), false).contains(r#"{"ignore_above":256,"type":"keyword"}"#));
    }

    #[test]
    fn a_failed_copy_renders_its_failures_and_a_delayed_one_its_delay() {
        let mut r = UnassignedReplica::at("ALLOCATION_FAILED", 0, "UNASSIGNED_UNEXPECTED");
        assert_eq!(
            unassigned_info_fields(&r),
            r#""reason":"ALLOCATION_FAILED","at":"1970-01-01T00:00:00.000Z","delayed":false,"allocation_status":"no_attempt""#
        );
        r.failed_allocations = 2;
        r.failed_node_ids = vec!["n1".into()];
        r.last_node = Some("n1".into());
        r.message = Some("failed shard on node [n1]: failed recovery".into());
        r.failure = Some("RecoveryFailedException: [i][0]: Recovery failed".into());
        assert_eq!(
            unassigned_info_fields(&r),
            concat!(
                r#""reason":"ALLOCATION_FAILED","at":"1970-01-01T00:00:00.000Z","failed_attempts":2,"failed_nodes":["n1"],"#,
                r#""delayed":false,"last_node":"n1","details":"failed shard on node [n1]: failed recovery, failure "#,
                r#"RecoveryFailedException: [i][0]: Recovery failed","allocation_status":"no_attempt""#
            )
        );
        let mut left = UnassignedReplica::at("NODE_LEFT", 0, "UNASSIGNED_UNEXPECTED");
        left.delayed = true;
        left.message = Some("node_left [n1]".into());
        assert!(unassigned_info_fields(&left).contains(r#""delayed":true,"details":"node_left [n1]""#));
        // the wire carries the message alone
        let wire = wire_unassigned_info(&r);
        assert_eq!((wire.message.as_deref(), wire.failed_allocations, wire.last_allocated_node_id.as_deref()), (r.message.as_deref(), 2, Some("n1")));
    }
}
