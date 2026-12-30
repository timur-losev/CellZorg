// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/gateway/GatewayMetaState.java
//     (createOnDiskPersistedState, LucenePersistedState)
//   server/src/main/java/org/elasticsearch/gateway/PersistedClusterStateService.java
//     (loadBestOnDiskState checks, FORMAT_PARAMS: gateway context, multi-project)
//   server/src/main/java/org/elasticsearch/gateway/MetaStateService.java (unreferenceAll)
//   server/src/main/java/org/elasticsearch/cluster/metadata/Manifest.java (empty manifest)
//   server/src/main/java/org/elasticsearch/cluster/metadata/Metadata.java
//     (toXContentChunkedWithMultiProjectFormat, oldestIndexVersionAllProjects)
//   server/src/main/java/org/elasticsearch/cluster/metadata/ProjectMetadata.java (toXContentChunked)
//   server/src/main/java/org/elasticsearch/cluster/metadata/DataStreamAlias.java (PARSER)
//   server/src/main/java/org/elasticsearch/cluster/metadata/IndexGraveyard.java
//     (Tombstone toXContent, addTombstone, purge, cluster.indices.tombstones.size)
//   server/src/main/java/org/elasticsearch/cluster/coordination/CoordinationMetadata.java
//     (toXContent, VotingConfigExclusion.toXContent)
//   server/src/main/java/org/elasticsearch/env/NodeMetadata.java (verifyUpgradeToCurrentVersion)
//
// The node's persisted cluster state. At startup the best on-disk state is
// loaded (or, on an empty data path, a cluster is bootstrapped with this
// node as its only voting member, as discovery.type=single-node does); the
// node then wins the election of the next term and publishes, and every
// later metadata change is published as a new cluster state version. Each
// publication is written in full (writeFullStateAndCommit).
//
// What this node does not model is carried through unchanged: the global
// metadata document is kept as its SMILE tree (templates, ILM policies,
// ingest pipelines, persistent settings, licenses, reserved state...), and
// the documents of indices it does not serve itself are rewritten byte for
// byte, so Elasticsearch reading the data path back finds all of it.
//
// Not ported (explicit, see DIVERGENCES): incremental writes
// (writeIncrementalStateAndCommit, which hard-deletes and adds only changed
// documents and merges the metadata index); every publication rewrites the
// whole state, which Elasticsearch reads the same way. Clusters with other
// master-eligible nodes are refused at startup.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use es_codec::cluster_state::{self, CommitData, DocKind, StateDoc, StateWriter};
use es_codec::index_metadata::{mapping_sha256, IndexMetadata, SettingValue, INDEX_VERSION_CURRENT, NODE_VERSION_CURRENT};
use es_codec::smile::{self, SmileValue};
use es_codec::smile_gen::SmileGenerator;
use es_codec::state_format;
use core_codec_lucene::java_hash::JavaHashSet;
use serde_json::Value;

use crate::engine::BoxErr;
use crate::uuids::random_base64_uuid;

/// Metadata.DEFAULT_PROJECT_ID
pub const DEFAULT_PROJECT_ID: &str = "default";
/// Manifest.FORMAT's file prefix
const MANIFEST_STATE_PREFIX: &str = "manifest-";
/// MetaStateService.GLOBAL_STATE_FILE_PREFIX (legacy global state files)
const GLOBAL_STATE_FILE_PREFIX: &str = "global-";
/// IndexGraveyard.SETTING_MAX_TOMBSTONES
const MAX_TOMBSTONES_SETTING: &str = "cluster.indices.tombstones.size";
const DEFAULT_MAX_TOMBSTONES: usize = 500;
/// Oldest node version whose data this node reads (9.0.0)
const OLDEST_READABLE_NODE_VERSION: i32 = 9_000_099;

/// An index document of the loaded state, with its mapping resolved.
#[derive(Debug, Clone)]
pub struct LoadedIndex {
    pub uuid: String,
    pub name: String,
    /// the document as stored
    pub doc: StateDoc,
    /// decoded IndexMetadata body (JSON view)
    pub metadata: Value,
    /// the mapping document it references, as stored
    pub mapping_doc: Option<StateDoc>,
    /// the uncompressed mapping source
    pub mapping_source: Option<Vec<u8>>,
}

impl LoadedIndex {
    /// IndexMetadata.fromXContent with the state's mappings.
    pub fn parse(&self) -> Result<IndexMetadata, BoxErr> {
        let mut mappings = BTreeMap::new();
        if let (Some(src), Some(hash)) = (&self.mapping_source, self.metadata.get("mappings_hash").and_then(Value::as_str)) {
            mappings.insert(hash.to_string(), src.clone());
        }
        let doc = serde_json::json!({ self.name.clone(): self.metadata.clone() });
        IndexMetadata::from_gateway_document(&doc, &mappings)
    }
}

/// IndexMetadata.getCompatibilityVersion of a decoded index document.
fn compatibility_version(metadata: &Value) -> i32 {
    let setting = |k: &str| metadata.get("settings").and_then(|s| s.get(k)).and_then(Value::as_str).and_then(|v| v.parse().ok());
    setting("index.version.compatibility").or_else(|| setting("index.version.created")).unwrap_or(INDEX_VERSION_CURRENT)
}

fn version_name(id: i32) -> String {
    format!("{}.{}.{}", id / 1_000_000, id / 10_000 % 100, id / 100 % 100)
}

/// NodeMetadata.verifyUpgradeToCurrentVersion for the version in the state.
fn verify_node_version(node_version: &str) -> Result<(), BoxErr> {
    let id: i32 = node_version.parse().map_err(|_| format!("invalid node version [{node_version}] in the persisted cluster state"))?;
    if id > NODE_VERSION_CURRENT {
        return Err(format!(
            "cannot downgrade a node from version [{}] to version [{}]",
            version_name(id),
            version_name(NODE_VERSION_CURRENT)
        )
        .into());
    }
    if id < OLDEST_READABLE_NODE_VERSION {
        return Err(format!("reading data written by version [{}] is not supported yet", version_name(id)).into());
    }
    Ok(())
}

fn smile_tree(build: impl FnOnce(&mut SmileGenerator)) -> SmileValue {
    let mut g = SmileGenerator::new();
    build(&mut g);
    smile::decode_tree(&g.finish()).expect("generated smile decodes")
}

fn write_tree(v: &SmileValue) -> Vec<u8> {
    let mut g = SmileGenerator::new();
    g.tree(v);
    g.finish()
}

/// Metadata.toXContent (gateway, multi-project) of a freshly bootstrapped
/// cluster: coordination metadata naming this node, the default project
/// with its empty index graveyard, no customs.
fn bootstrap_global(cluster_uuid: &str, node_id: &str) -> SmileValue {
    smile_tree(|g| {
        g.start_object();
        g.field_name("meta-data").start_object();
        g.field_long("version", 0);
        g.field_string("cluster_uuid", cluster_uuid);
        g.field_bool("cluster_uuid_committed", true);
        g.field_name("cluster_coordination").start_object();
        g.field_long("term", 0);
        g.field_name("last_committed_config").start_array().string(node_id).end_array();
        g.field_name("last_accepted_config").start_array().string(node_id).end_array();
        g.field_name("voting_config_exclusions").start_array().end_array();
        g.end_object();
        g.field_name("projects").start_array();
        g.start_object();
        g.field_string("id", DEFAULT_PROJECT_ID);
        g.field_name("templates").start_object().end_object();
        g.field_name("index-graveyard").start_object();
        g.field_name("tombstones").start_array().end_array();
        g.end_object();
        g.end_object();
        g.end_array();
        g.field_name("reserved_state").start_object().end_object();
        g.end_object();
        g.end_object();
    })
}

fn meta_data(global: &mut SmileValue) -> Result<&mut SmileValue, BoxErr> {
    global.get_mut("meta-data").ok_or_else(|| "global metadata without [meta-data]".into())
}

fn string_list(v: Option<&SmileValue>) -> Vec<String> {
    match v {
        Some(SmileValue::Array(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        _ => Vec::new(),
    }
}

/// A data stream of the default project, as far as index expressions need
/// it (DataStream.toXContent fields: name, indices, failure_indices,
/// hidden, system, allow_custom_routing).
#[derive(Debug, Clone, PartialEq)]
pub struct DataStreamInfo {
    pub name: String,
    pub hidden: bool,
    pub system: bool,
    /// backing index names, oldest first
    pub indices: Vec<String>,
    /// failure-store index names, oldest first
    pub failure_indices: Vec<String>,
    /// allow_custom_routing (what search routing honours)
    pub allow_custom_routing: bool,
    /// index_mode ("time_series", "logsdb", ...), None for standard
    pub index_mode: Option<String>,
    /// rollover_on_write: the next write rolls the data stream over first
    pub rollover_on_write: bool,
    /// failure_rollover_on_write: the next write to the failure store rolls
    /// it over first (a failure store without indices is marked)
    pub failure_rollover_on_write: bool,
    /// options.failure_store.enabled, when the options set it
    pub failure_store_option: Option<bool>,
    pub generation: u64,
    /// a replicated (CCR follower) data stream, which never rolls over
    pub replicated: bool,
    /// the data stream's own settings (the data stream settings API),
    /// flat, which its effective template applies over the template's
    pub settings: crate::templates::TemplateSettings,
    /// the data stream's own mappings (the data stream mappings API), as
    /// JSON, when they are not empty: its effective template merges them
    pub mappings: Option<Vec<u8>>,
}

/// DataStreamAlias as stored: the data streams it points to (in the
/// stored order, a java.util.HashSet's), its write data stream, and each
/// data stream's filter (uncompressed JSON) in the stored order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DataStreamAliasInfo {
    pub name: String,
    pub data_streams: Vec<String>,
    pub write_data_stream: Option<String>,
    pub filters: Vec<(String, Vec<u8>)>,
}

impl DataStreamAliasInfo {
    /// DataStreamAlias.getFilter
    pub fn filter(&self, data_stream: &str) -> Option<&[u8]> {
        self.filters.iter().find(|(ds, _)| ds == data_stream).map(|(_, f)| f.as_slice())
    }
}

/// The data streams and data stream aliases of the default project.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DataStreams {
    pub streams: Vec<DataStreamInfo>,
    pub aliases: Vec<DataStreamAliasInfo>,
}

impl DataStreams {
    /// A data stream alias of that name exists.
    pub fn has_alias(&self, name: &str) -> bool {
        self.aliases.iter().any(|a| a.name == name)
    }
}

/// The node's view of the persisted cluster state and its writer.
pub struct GatewayState {
    writer: StateWriter,
    data: PathBuf,
    node_id: String,
    cluster_uuid: String,
    current_term: i64,
    /// version of the last accepted (and committed) cluster state
    version: i64,
    /// ClusterState.stateUUID of that state: a new random UUID at every
    /// publication (never persisted)
    state_uuid: String,
    /// {"meta-data": {...}}
    global: SmileValue,
    /// index documents this node does not serve, as stored
    foreign: Vec<StateDoc>,
    /// mapping documents those reference, as stored
    foreign_mappings: Vec<StateDoc>,
    /// iteration order of the default project's component templates map
    /// (templates.rs)
    pub(crate) component_order: JavaHashSet,
    /// iteration order of its composable index templates map
    /// (index_templates.rs)
    pub(crate) index_template_order: JavaHashSet,
    /// the desired nodes as the live state holds them (desired_nodes.rs):
    /// their exact sizes and map order, which the stored form (sizes as
    /// ByteSizeValue.toString writes them) does not keep. None until they
    /// change in this process: a loaded state reads them from the custom.
    pub(crate) desired_nodes: Option<Option<crate::desired_nodes::DesiredNodes>>,
    /// the cluster's persistent tasks as the live state holds them, with
    /// their assignments (persistent_tasks.rs); None until they change in
    /// this process
    pub(crate) persistent_tasks: Option<crate::persistent_tasks::ClusterPersistentTasks>,
    /// the desired balance computations this node ran (desired_balance)
    pub(crate) balance: crate::desired_balance::Computations,
    /// the timings of the publications of the task holding the state
    /// (master_service.rs), until the task ends
    publication: Option<crate::master_service::Publication>,
}

impl GatewayState {
    /// GatewayMetaState.start on a master-eligible data node: load the best
    /// on-disk state (one data path), check it belongs to this node and can
    /// be led by it alone, or bootstrap a new cluster. Returns the state and
    /// the index documents found; nothing is written yet.
    pub fn load(data: &Path, node_id: &str) -> Result<(GatewayState, Vec<LoadedIndex>), BoxErr> {
        let state_dir = data.join(state_format::STATE_DIR_NAME);
        let on_disk = cluster_state::load(&state_dir)?;
        let writer = StateWriter::open(&state_dir)?;
        let Some(on_disk) = on_disk else {
            let cluster_uuid = random_base64_uuid();
            let gw = GatewayState {
                writer,
                data: data.to_path_buf(),
                node_id: node_id.to_string(),
                global: bootstrap_global(&cluster_uuid, node_id),
                cluster_uuid,
                current_term: 0,
                version: 0,
                state_uuid: random_base64_uuid(),
                foreign: Vec::new(),
                foreign_mappings: Vec::new(),
                component_order: JavaHashSet::new(),
                index_template_order: JavaHashSet::new(),
                desired_nodes: None,
                persistent_tasks: None,
                balance: Default::default(),
                publication: None,
            };
            return Ok((gw, Vec::new()));
        };
        let commit = CommitData::from_user_data(&on_disk.user_data)?;
        if commit.node_id != node_id {
            return Err(format!(
                "the index containing the cluster metadata under the data path [{}] belongs to a node with ID [{}] but this node's ID is [{node_id}]",
                data.display(),
                commit.node_id
            )
            .into());
        }
        verify_node_version(&commit.node_version)?;

        let mut global = None;
        let mut mappings: BTreeMap<String, (StateDoc, Vec<u8>)> = BTreeMap::new();
        let mut index_docs = Vec::new();
        for doc in on_disk.docs {
            match doc.kind {
                DocKind::Global => global = Some(smile::decode_tree(&doc.smile)?),
                DocKind::Mapping => {
                    if doc.project_id.as_deref().unwrap_or(DEFAULT_PROJECT_ID) != DEFAULT_PROJECT_ID {
                        return Err(format!("mapping of project [{:?}]: multiple projects are not supported yet", doc.project_id).into());
                    }
                    // {"content": <binary compressed source>}, keyed by the
                    // hash of the source (MappingMetadata.getSha256)
                    let tree = smile::decode_tree(&doc.smile)?;
                    let Some(SmileValue::Binary(content)) = tree.get("content") else {
                        return Err("invalid mapping metadata: expected [content] as binary".into());
                    };
                    let source = cluster_state::uncompress(content)?;
                    let hash = mapping_sha256(&source);
                    if mappings.insert(hash.clone(), (doc, source)).is_some() {
                        return Err(format!("duplicate metadata found for mapping hash [{hash}] in project [{DEFAULT_PROJECT_ID}]").into());
                    }
                }
                DocKind::Index => index_docs.push(doc),
            }
        }
        let mut global = global.ok_or("no global metadata found")?;
        let md = meta_data(&mut global)?;
        let projects = match md.get("projects") {
            Some(SmileValue::Array(p)) => p.iter().filter_map(|p| p.get("id").and_then(SmileValue::as_str)).collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        if projects != [DEFAULT_PROJECT_ID] {
            return Err(format!("projects {projects:?}: only the default project is supported").into());
        }
        let coordination = md.get("cluster_coordination").ok_or("global metadata without [cluster_coordination]")?;
        let accepted_term = coordination.get("term").and_then(SmileValue::as_i64).unwrap_or(0);
        if !commit.cluster_uuid_committed {
            // a node that never joined a cluster: bootstrapped below
        } else {
            let voters = string_list(coordination.get("last_committed_config"));
            if voters != [node_id] {
                return Err(format!(
                    "this node cannot lead the cluster alone: its voting configuration is {voters:?}; clusters of several master-eligible nodes are not supported yet"
                )
                .into());
            }
        }

        let mut indices = Vec::new();
        let mut uuids = std::collections::BTreeSet::new();
        for doc in index_docs {
            if doc.project_id.as_deref().unwrap_or(DEFAULT_PROJECT_ID) != DEFAULT_PROJECT_ID {
                return Err(format!("index of project [{:?}]: multiple projects are not supported yet", doc.project_id).into());
            }
            let v = smile::decode(&doc.smile)?;
            let (name, metadata) = v.as_object().and_then(|o| o.iter().next()).ok_or("empty index metadata")?;
            if !uuids.insert(doc.key.clone()) {
                return Err(format!("duplicate metadata found for [{name}/{}] in [{}]", doc.key, data.display()).into());
            }
            let (mapping_doc, mapping_source) = match metadata.get("mappings_hash").and_then(Value::as_str) {
                Some(hash) => {
                    let (d, s) = mappings.get(hash).ok_or_else(|| format!("index [{name}] references unknown mapping hash [{hash}]"))?;
                    (Some(d.clone()), Some(s.clone()))
                }
                None => (None, None),
            };
            indices.push(LoadedIndex {
                uuid: doc.key.clone(),
                name: name.clone(),
                doc,
                metadata: metadata.clone(),
                mapping_doc,
                mapping_source,
            });
        }

        let mut gw = GatewayState {
            writer,
            data: data.to_path_buf(),
            node_id: node_id.to_string(),
            cluster_uuid: commit.cluster_uuid.clone(),
            current_term: commit.current_term.max(accepted_term),
            version: commit.last_accepted_version,
            state_uuid: random_base64_uuid(),
            global,
            foreign: Vec::new(),
            foreign_mappings: Vec::new(),
            component_order: JavaHashSet::new(),
            index_template_order: JavaHashSet::new(),
            desired_nodes: None,
            persistent_tasks: None,
            balance: Default::default(),
            publication: None,
        };
        gw.component_order = crate::templates::load_template_order(gw.project_mut()?, crate::templates::COMPONENT_TEMPLATE_CUSTOM);
        gw.index_template_order = crate::templates::load_template_order(gw.project_mut()?, crate::templates::INDEX_TEMPLATE_CUSTOM);
        if !commit.cluster_uuid_committed {
            gw.bootstrap_existing()?;
        }
        Ok((gw, indices))
    }

    /// A node with state but no committed cluster: single-node discovery
    /// bootstraps it with itself as the voting configuration.
    fn bootstrap_existing(&mut self) -> Result<(), BoxErr> {
        if self.cluster_uuid.is_empty() || self.cluster_uuid == "_na_" {
            self.cluster_uuid = random_base64_uuid();
        }
        let (uuid, node) = (self.cluster_uuid.clone(), self.node_id.clone());
        let md = meta_data(&mut self.global)?;
        set_field(md, "cluster_uuid", SmileValue::String(uuid));
        set_field(md, "cluster_uuid_committed", SmileValue::Bool(true));
        let coordination = md.get_mut("cluster_coordination").ok_or("global metadata without [cluster_coordination]")?;
        let config = SmileValue::Array(vec![SmileValue::String(node)]);
        set_field(coordination, "last_committed_config", config.clone());
        set_field(coordination, "last_accepted_config", config);
        Ok(())
    }

    pub fn cluster_uuid(&self) -> &str {
        &self.cluster_uuid
    }

    /// CoordinationMetadata.getVotingConfigExclusions: the (node_id,
    /// node_name) pairs, as stored
    pub fn voting_config_exclusions(&self) -> Vec<(String, String)> {
        let Some(SmileValue::Array(items)) = self
            .global
            .get("meta-data")
            .and_then(|m| m.get("cluster_coordination"))
            .and_then(|c| c.get("voting_config_exclusions"))
        else {
            return Vec::new();
        };
        items
            .iter()
            .filter_map(|e| Some((e.get("node_id")?.as_str()?.to_string(), e.get("node_name")?.as_str()?.to_string())))
            .collect()
    }

    /// CoordinationMetadata with these exclusions (VotingConfigExclusion
    /// .toXContent: node_id, then node_name)
    pub(crate) fn set_voting_config_exclusions(&mut self, exclusions: &[(String, String)]) -> Result<(), BoxErr> {
        let md = meta_data(&mut self.global)?;
        let coordination = md.get_mut("cluster_coordination").ok_or("global metadata without [cluster_coordination]")?;
        let items = exclusions
            .iter()
            .map(|(id, name)| {
                SmileValue::Object(vec![
                    ("node_id".into(), SmileValue::String(id.clone())),
                    ("node_name".into(), SmileValue::String(name.clone())),
                ])
            })
            .collect();
        set_field(coordination, "voting_config_exclusions", SmileValue::Array(items));
        Ok(())
    }

    /// The default project of the global metadata (ProjectMetadata as
    /// stored: id, templates, index-graveyard, customs by type).
    pub(crate) fn project(&self) -> Option<&SmileValue> {
        let Some(SmileValue::Array(projects)) = self.global.get("meta-data").and_then(|m| m.get("projects")) else {
            return None;
        };
        projects.iter().find(|p| p.get("id").and_then(SmileValue::as_str) == Some(DEFAULT_PROJECT_ID))
    }

    pub(crate) fn project_mut(&mut self) -> Result<&mut SmileValue, BoxErr> {
        let md = meta_data(&mut self.global)?;
        let Some(SmileValue::Array(projects)) = md.get_mut("projects") else {
            return Err("global metadata without [projects]".into());
        };
        projects
            .iter_mut()
            .find(|p| p.get("id").and_then(SmileValue::as_str) == Some(DEFAULT_PROJECT_ID))
            .ok_or_else(|| "global metadata without the default project".into())
    }

    /// Replace (or add, after the others) a custom of the default project.
    /// The customs map of ProjectMetadata is an HPPC map whose iteration
    /// order is seeded per process, so no position is a contract.
    pub(crate) fn set_project_custom(&mut self, name: &str, v: SmileValue) -> Result<(), BoxErr> {
        set_field(self.project_mut()?, name, v);
        Ok(())
    }

    /// Replace (or add, after the others) a field of the default project,
    /// such as its legacy "templates".
    pub(crate) fn set_project_field(&mut self, name: &str, v: SmileValue) -> Result<(), BoxErr> {
        set_field(self.project_mut()?, name, v);
        Ok(())
    }

    /// The default project's data streams.
    pub fn data_streams(&self) -> Result<DataStreams, BoxErr> {
        data_streams(&self.global)
    }

    pub fn current_term(&self) -> i64 {
        self.current_term
    }

    pub fn version(&self) -> i64 {
        self.version
    }

    pub fn state_uuid(&self) -> &str {
        &self.state_uuid
    }

    /// The global metadata as stored (`meta-data`).
    pub fn global_metadata(&self) -> Option<&SmileValue> {
        self.global.get("meta-data")
    }

    /// Metadata.persistentSettings: the global metadata's `settings`, as
    /// Settings.fromXContent reads them (nested objects flatten into dotted
    /// keys, arrays are list settings, other scalars read as their text).
    pub fn persistent_settings(&self) -> crate::cluster_settings::FlatSettings {
        fn walk(prefix: &str, v: &SmileValue, out: &mut crate::cluster_settings::FlatSettings) {
            let text = |v: &SmileValue| match v {
                SmileValue::String(s) => Some(s.clone()),
                SmileValue::Bool(b) => Some(b.to_string()),
                SmileValue::Int(i) => Some(i.to_string()),
                SmileValue::Long(l) => Some(l.to_string()),
                _ => None,
            };
            match v {
                SmileValue::Object(fields) => {
                    for (k, child) in fields {
                        let key = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                        walk(&key, child, out);
                    }
                }
                SmileValue::Array(items) => {
                    out.insert(prefix.to_string(), SettingValue::List(items.iter().filter_map(text).collect()));
                }
                scalar => {
                    if let Some(t) = text(scalar) {
                        out.insert(prefix.to_string(), SettingValue::Str(t));
                    }
                }
            }
        }
        let mut out = crate::cluster_settings::FlatSettings::new();
        if let Some(settings) = self.global.get("meta-data").and_then(|m| m.get("settings")) {
            walk("", settings, &mut out);
        }
        out
    }

    /// Metadata.toXContent (gateway): the persistent settings, flat and
    /// sorted, follow the coordination metadata, and only when there are
    /// any.
    pub(crate) fn set_persistent_settings(&mut self, settings: &crate::cluster_settings::FlatSettings) -> Result<(), BoxErr> {
        let SmileValue::Object(fields) = meta_data(&mut self.global)? else {
            return Err("global metadata [meta-data] is not an object".into());
        };
        fields.retain(|(k, _)| k != "settings");
        if settings.is_empty() {
            return Ok(());
        }
        let value = SmileValue::Object(
            settings
                .iter()
                .map(|(k, v)| {
                    let v = match v {
                        SettingValue::Str(s) => SmileValue::String(s.clone()),
                        SettingValue::List(l) => SmileValue::Array(l.iter().map(|s| SmileValue::String(s.clone())).collect()),
                    };
                    (k.clone(), v)
                })
                .collect(),
        );
        let at = fields.iter().position(|(k, _)| k == "cluster_coordination").map_or(0, |i| i + 1);
        fields.insert(at, ("settings".to_string(), value));
        Ok(())
    }

    /// A cluster custom of the metadata (Metadata.customs), as stored.
    pub fn cluster_custom(&self, name: &str) -> Option<&SmileValue> {
        self.global.get("meta-data").and_then(|m| m.get(name))
    }

    /// Replace, add or (None) remove a cluster custom. Metadata writes its
    /// customs after the projects and before reserved_state; the customs
    /// map is an HPPC map, so their relative order is no contract.
    pub(crate) fn set_cluster_custom(&mut self, name: &str, v: Option<SmileValue>) -> Result<(), BoxErr> {
        let SmileValue::Object(fields) = meta_data(&mut self.global)? else {
            return Err("global metadata [meta-data] is not an object".into());
        };
        match v {
            None => fields.retain(|(k, _)| k != name),
            Some(v) => match fields.iter_mut().find(|(k, _)| k == name) {
                Some((_, slot)) => *slot = v,
                None => {
                    let at = fields.iter().position(|(k, _)| k == "reserved_state").unwrap_or(fields.len());
                    fields.insert(at, (name.to_string(), v));
                }
            },
        }
        Ok(())
    }

    /// The default project's fields (templates, index-graveyard and its
    /// customs) as stored, without its id.
    pub fn project_fields(&self) -> Vec<(String, SmileValue)> {
        match self.project() {
            Some(SmileValue::Object(fields)) => fields.iter().filter(|(k, _)| k != "id").cloned().collect(),
            _ => Vec::new(),
        }
    }

    /// Keep an index this node does not serve: its documents are written
    /// back unchanged at every publication.
    pub fn keep_foreign(&mut self, idx: &LoadedIndex) {
        self.foreign.push(idx.doc.clone());
        if let Some(m) = &idx.mapping_doc {
            if !self.foreign_mappings.iter().any(|x| x.key == m.key) {
                self.foreign_mappings.push(m.clone());
            }
        }
    }

    /// Keep an index this node meant to serve but could not open, with its
    /// current metadata.
    pub fn keep_foreign_metadata(&mut self, meta: &IndexMetadata) {
        self.foreign.push(index_doc(meta));
        if let Some(m) = mapping_doc(meta) {
            if !self.foreign_mappings.iter().any(|x| x.key == m.key) {
                self.foreign_mappings.push(m);
            }
        }
    }

    /// The election this node wins at startup: the next term, accepted and
    /// published with the given indices.
    pub fn elect_and_publish(&mut self, owned: &[IndexMetadata]) -> Result<(), BoxErr> {
        self.current_term += 1;
        let term = self.current_term;
        let md = meta_data(&mut self.global)?;
        let coordination = md.get_mut("cluster_coordination").ok_or("global metadata without [cluster_coordination]")?;
        set_long(coordination, "term", term);
        self.publish(owned, &[])
    }

    /// Accept and commit the next cluster state version: the global
    /// metadata (with tombstones for `deleted` indices), the foreign
    /// documents as read and `owned` from this node's metadata.
    pub fn publish(&mut self, owned: &[IndexMetadata], deleted: &[(String, String)]) -> Result<(), BoxErr> {
        self.publish_state(owned, deleted, true)
    }

    /// Accept and commit the next cluster state version whose metadata is
    /// unchanged (a routing change only): its metadata version stays.
    pub fn publish_routing(&mut self, owned: &[IndexMetadata]) -> Result<(), BoxErr> {
        self.publish_state(owned, &[], false)
    }

    /// The publications of the task that held the state, now it ends.
    pub(crate) fn take_publication(&mut self) -> Option<crate::master_service::Publication> {
        self.publication.take()
    }

    fn publish_state(&mut self, owned: &[IndexMetadata], deleted: &[(String, String)], metadata_changed: bool) -> Result<(), BoxErr> {
        // ClusterStatePublicationEvent: the context built (the documents),
        // then committed (written)
        let start = std::time::Instant::now();
        let result = self.write_state(owned, deleted, metadata_changed);
        let end = std::time::Instant::now();
        let (context_construction, commit) = match &result {
            Ok(written) => (written.saturating_duration_since(start), end.saturating_duration_since(*written)),
            Err(_) => (end.saturating_duration_since(start), std::time::Duration::ZERO),
        };
        let p = self.publication.get_or_insert(crate::master_service::Publication {
            start,
            context_construction: std::time::Duration::ZERO,
            commit: std::time::Duration::ZERO,
            end,
            metadata_changed: false,
            failed: false,
        });
        p.context_construction += context_construction;
        p.commit += commit;
        p.end = end;
        p.metadata_changed |= metadata_changed;
        p.failed |= result.is_err();
        result.map(|_| ())
    }

    /// The state written: returns when its documents were built (the
    /// commit began).
    fn write_state(
        &mut self,
        owned: &[IndexMetadata],
        deleted: &[(String, String)],
        metadata_changed: bool,
    ) -> Result<std::time::Instant, BoxErr> {
        // the reroute that follows a state whose routing table changes (or
        // the reroute API's, which publishes the routing alone)
        self.balance.on_publish(owned, self.foreign.len(), !metadata_changed);
        self.version += 1;
        self.state_uuid = random_base64_uuid();
        let md = meta_data(&mut self.global)?;
        if metadata_changed {
            let metadata_version = md.get("version").and_then(SmileValue::as_i64).unwrap_or(0) + 1;
            set_long(md, "version", metadata_version);
        }
        if !deleted.is_empty() {
            add_tombstones(md, deleted)?;
        }

        let mut docs = vec![StateDoc {
            kind: DocKind::Global,
            key: "global".into(),
            project_id: None,
            smile: write_tree(&self.global),
        }];
        let mut mappings = self.foreign_mappings.clone();
        for m in owned.iter().filter_map(mapping_doc) {
            if !mappings.iter().any(|x| x.key == m.key) {
                mappings.push(m);
            }
        }
        docs.extend(mappings);
        docs.extend(self.foreign.iter().cloned());
        docs.extend(owned.iter().map(index_doc));

        let oldest = self.oldest_index_version(owned);
        let commit = CommitData {
            current_term: self.current_term,
            last_accepted_version: self.version,
            node_version: NODE_VERSION_CURRENT.to_string(),
            oldest_index_version: oldest,
            node_id: self.node_id.clone(),
            cluster_uuid: self.cluster_uuid.clone(),
            cluster_uuid_committed: true,
        };
        let written = std::time::Instant::now();
        self.writer.write_full_state(&docs, &commit)?;
        Ok(written)
    }

    /// Metadata.oldestIndexVersionAllProjects over every index of the state
    /// (IndexVersion.current() when there is none).
    pub fn oldest_index_version(&self, owned: &[IndexMetadata]) -> i32 {
        let mut oldest = INDEX_VERSION_CURRENT;
        for d in &self.foreign {
            if let Ok(v) = smile::decode(&d.smile) {
                if let Some((_, body)) = v.as_object().and_then(|o| o.iter().next()) {
                    oldest = oldest.min(compatibility_version(body));
                }
            }
        }
        for m in owned {
            let v = m
                .setting("index.version.compatibility")
                .or_else(|| m.setting("index.version.created"))
                .and_then(|v| v.parse().ok())
                .unwrap_or(INDEX_VERSION_CURRENT);
            oldest = oldest.min(v);
        }
        oldest
    }

    /// MetaStateService.unreferenceAll: an empty manifest file, so legacy
    /// per-index files only serve dangling-index detection, and no legacy
    /// global state files.
    pub fn unreference_legacy_files(&self) -> Result<(), BoxErr> {
        let manifest = state_format::encode(|g| {
            g.field_long("current_term", 0);
            g.field_long("cluster_state_version", 0);
            g.field_long("generation", -1);
            g.field_name("index_generations").start_array().end_array();
        });
        state_format::write_and_cleanup(MANIFEST_STATE_PREFIX, &self.data, &manifest)?;
        let state_dir = self.data.join(state_format::STATE_DIR_NAME);
        if let Ok(entries) = std::fs::read_dir(&state_dir) {
            for e in entries.flatten() {
                if e.file_name().to_string_lossy().starts_with(GLOBAL_STATE_FILE_PREFIX) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        Ok(())
    }
}

fn set_field(obj: &mut SmileValue, name: &str, v: SmileValue) {
    if let SmileValue::Object(fields) = obj {
        match fields.iter_mut().find(|(k, _)| k == name) {
            Some((_, slot)) => *slot = v,
            None => fields.push((name.to_string(), v)),
        }
    }
}

/// A long the way XContentBuilder writes one: an int token when it fits.
fn set_long(obj: &mut SmileValue, name: &str, v: i64) {
    let token = match i32::try_from(v) {
        Ok(i) => SmileValue::Int(i),
        Err(_) => SmileValue::Long(v),
    };
    set_field(obj, name, token);
}

/// The default project's data streams (DataStreamMetadata, the
/// "data_stream" custom: {"data_stream": {name: DataStream},
/// "data_stream_aliases": {name: DataStreamAlias}}).
pub fn data_streams(global: &SmileValue) -> Result<DataStreams, BoxErr> {
    let Some(SmileValue::Array(projects)) = global.get("meta-data").and_then(|m| m.get("projects")) else {
        return Ok(DataStreams::default());
    };
    let Some(project) = projects.iter().find(|p| p.get("id").and_then(SmileValue::as_str) == Some(DEFAULT_PROJECT_ID)) else {
        return Ok(DataStreams::default());
    };
    let Some(custom) = project.get("data_stream") else {
        return Ok(DataStreams::default());
    };
    let custom = custom.to_json();
    let names = |v: Option<&Value>, what: &str| -> Result<Vec<String>, BoxErr> {
        let Some(v) = v else { return Ok(Vec::new()) };
        v.as_array()
            .ok_or_else(|| format!("[{what}] must be an array"))?
            .iter()
            .map(|i| {
                i.get("index_name").and_then(Value::as_str).map(str::to_string).ok_or_else(|| format!("[{what}] entry without [index_name]").into())
            })
            .collect()
    };
    let mut out = DataStreams::default();
    if let Some(streams) = custom.get("data_stream").and_then(Value::as_object) {
        for (name, ds) in streams {
            out.streams.push(DataStreamInfo {
                name: name.clone(),
                hidden: ds.get("hidden").and_then(Value::as_bool).unwrap_or(false),
                system: ds.get("system").and_then(Value::as_bool).unwrap_or(false),
                indices: names(ds.get("indices"), "indices")?,
                failure_indices: names(ds.get("failure_indices"), "failure_indices")?,
                allow_custom_routing: ds.get("allow_custom_routing").and_then(Value::as_bool).unwrap_or(false),
                index_mode: ds.get("index_mode").and_then(Value::as_str).map(str::to_string),
                rollover_on_write: ds.get("rollover_on_write").and_then(Value::as_bool).unwrap_or(false),
                failure_rollover_on_write: ds.get("failure_rollover_on_write").and_then(Value::as_bool).unwrap_or(false),
                failure_store_option: ds
                    .get("options")
                    .and_then(|o| o.get("failure_store"))
                    .and_then(|f| f.get("enabled"))
                    .and_then(Value::as_bool),
                generation: ds.get("generation").and_then(Value::as_u64).unwrap_or(1),
                replicated: ds.get("replicated").and_then(Value::as_bool).unwrap_or(false),
                settings: match ds.get("settings") {
                    None | Some(Value::Null) => Default::default(),
                    Some(s) => es_codec::settings_tree::flatten(s).ok_or_else(|| format!("data stream [{name}]: unreadable [settings]"))?,
                },
                mappings: ds.get("mappings").and_then(stored_mappings),
            });
        }
    }
    out.aliases = data_stream_aliases(&custom)?;
    Ok(out)
}

/// The DataStreamAlias entries of a DataStreamMetadata custom (as its
/// decoded tree), in their stored order.
pub fn data_stream_aliases(custom: &Value) -> Result<Vec<DataStreamAliasInfo>, BoxErr> {
    let mut out = Vec::new();
    if let Some(aliases) = custom.get("data_stream_aliases").and_then(Value::as_object) {
        for (name, a) in aliases {
            let data_streams: Vec<String> = a
                .get("data_streams")
                .and_then(Value::as_array)
                .ok_or_else(|| format!("data stream alias [{name}] without [data_streams]"))?
                .iter()
                .map(|v| v.as_str().map(str::to_string).ok_or_else(|| format!("data stream alias [{name}]: a data stream name is not a string")))
                .collect::<Result<_, _>>()?;
            let mut filters = Vec::new();
            match a.get("filters").or_else(|| a.get("filter")) {
                // DataStreamAlias.PARSER: before 8.7.0 one filter applied to
                // every data stream of the alias
                Some(one) if a.get("filters").is_none() => {
                    let raw = stored_filter(one).ok_or_else(|| format!("data stream alias [{name}]: unreadable [filter]"))?;
                    for ds in &data_streams {
                        filters.push((ds.clone(), raw.clone()));
                    }
                }
                Some(Value::Object(map)) => {
                    for (ds, f) in map {
                        let raw = stored_filter(f).ok_or_else(|| format!("data stream alias [{name}]: unreadable filter of [{ds}]"))?;
                        filters.push((ds.clone(), raw));
                    }
                }
                _ => {}
            }
            out.push(DataStreamAliasInfo {
                name: name.clone(),
                data_streams,
                write_data_stream: a.get("write_data_stream").and_then(Value::as_str).map(str::to_string),
                filters,
            });
        }
    }
    Ok(out)
}

/// A data stream alias filter as stored: compressed bytes (base64 in the
/// decoded tree, the gateway form) or the filter object (the API form).
fn stored_filter(v: &Value) -> Option<Vec<u8>> {
    match v {
        Value::Object(_) => serde_json::to_vec(v).ok(),
        Value::String(b64) => {
            let bytes = cluster_state::base64_std_decode(b64).ok()?;
            if bytes.starts_with(cluster_state::DEFLATE_HEADER) {
                cluster_state::uncompress(&bytes).ok()
            } else {
                Some(bytes)
            }
        }
        _ => None,
    }
}

/// A stored data stream's own mappings beyond EMPTY_MAPPINGS, as JSON: the
/// binary (base64 in the decoded tree) or object form of anything but `{}`.
fn stored_mappings(v: &Value) -> Option<Vec<u8>> {
    let raw = match v {
        Value::Object(o) if o.is_empty() => return None,
        Value::Object(_) => return Some(v.to_string().into_bytes()),
        Value::String(b64) => {
            let bytes = cluster_state::base64_std_decode(b64).unwrap_or_default();
            if bytes.starts_with(cluster_state::DEFLATE_HEADER) { cluster_state::uncompress(&bytes).unwrap_or_default() } else { bytes }
        }
        _ => return None,
    };
    match serde_json::from_slice::<Value>(&raw) {
        Ok(Value::Object(o)) if o.is_empty() => None,
        _ => Some(raw),
    }
}

/// IndexGraveyard.Builder.addTombstone + build(settings): append, then purge
/// the oldest beyond cluster.indices.tombstones.size.
fn add_tombstones(md: &mut SmileValue, deleted: &[(String, String)]) -> Result<(), BoxErr> {
    let max = md
        .get("settings")
        .and_then(|s| s.get(MAX_TOMBSTONES_SETTING))
        .and_then(SmileValue::as_str)
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(DEFAULT_MAX_TOMBSTONES);
    let now = crate::shard::now_millis() as i64;
    let Some(SmileValue::Array(projects)) = md.get_mut("projects") else {
        return Err("global metadata without [projects]".into());
    };
    let project = projects
        .iter_mut()
        .find(|p| p.get("id").and_then(SmileValue::as_str) == Some(DEFAULT_PROJECT_ID))
        .ok_or("global metadata without the default project")?;
    if project.get("index-graveyard").is_none() {
        set_field(project, "index-graveyard", SmileValue::Object(vec![("tombstones".into(), SmileValue::Array(Vec::new()))]));
    }
    let graveyard = project.get_mut("index-graveyard").expect("just ensured");
    if graveyard.get("tombstones").is_none() {
        set_field(graveyard, "tombstones", SmileValue::Array(Vec::new()));
    }
    let Some(SmileValue::Array(tombstones)) = graveyard.get_mut("tombstones") else {
        return Err("[tombstones] must be an array".into());
    };
    for (name, uuid) in deleted {
        tombstones.push(SmileValue::Object(vec![
            (
                "index".into(),
                SmileValue::Object(vec![
                    ("index_name".into(), SmileValue::String(name.clone())),
                    ("index_uuid".into(), SmileValue::String(uuid.clone())),
                ]),
            ),
            ("delete_date_in_millis".into(), SmileValue::Long(now)),
        ]));
    }
    if tombstones.len() > max {
        let excess = tombstones.len() - max;
        tombstones.drain(..excess);
    }
    Ok(())
}

/// addIndexMetadataDocuments' content for one of this node's indices.
pub fn index_doc(meta: &IndexMetadata) -> StateDoc {
    StateDoc {
        kind: DocKind::Index,
        key: meta.uuid().to_string(),
        project_id: Some(DEFAULT_PROJECT_ID.into()),
        smile: meta.to_gateway_smile(),
    }
}

/// addMappingDocuments' content: {"content": <compressed source>}.
pub fn mapping_doc(meta: &IndexMetadata) -> Option<StateDoc> {
    let source = meta.mapping.as_ref()?;
    let mut g = SmileGenerator::new();
    g.start_object();
    g.field_name("content").binary(&es_codec::index_metadata::compress(source));
    g.end_object();
    Some(StateDoc {
        kind: DocKind::Mapping,
        key: mapping_sha256(source),
        project_id: Some(DEFAULT_PROJECT_ID.into()),
        smile: g.finish(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graveyard_appends_and_purges() {
        let mut g = bootstrap_global("c", "n");
        let md = meta_data(&mut g).unwrap();
        set_field(
            md,
            "settings",
            SmileValue::Object(vec![(MAX_TOMBSTONES_SETTING.into(), SmileValue::String("2".into()))]),
        );
        for i in 0..3 {
            add_tombstones(md, &[(format!("i{i}"), format!("u{i}"))]).unwrap();
        }
        let v = g.to_json();
        let names: Vec<&str> = v["meta-data"]["projects"][0]["index-graveyard"]["tombstones"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["index"]["index_name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["i1", "i2"]);
    }

    #[test]
    fn node_versions_are_checked() {
        assert!(verify_node_version("9060099").is_ok());
        assert_eq!(
            verify_node_version("9070099").unwrap_err().to_string(),
            "cannot downgrade a node from version [9.7.0] to version [9.6.0]"
        );
        assert!(verify_node_version("8190099").is_err());
    }
}
