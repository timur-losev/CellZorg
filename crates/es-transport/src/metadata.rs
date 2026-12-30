// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   cluster/metadata/Metadata.java (readFrom, writeTo, readClusterCustoms)
//   cluster/metadata/ProjectMetadata.java (readFrom, writeTo, readProjectCustoms)
//   cluster/metadata/ProjectId.java (readFrom, writeTo)
//   cluster/coordination/CoordinationMetadata.java (writeTo,
//     VotingConfiguration, VotingConfigExclusion)
//   cluster/metadata/DiffableStringMap.java (readFrom, writeTo)
//   cluster/metadata/IndexTemplateMetadata.java (readFrom, writeTo)
//   cluster/metadata/IndexGraveyard.java (IndexGraveyard and Tombstone:
//     StreamInput constructors, writeTo, TYPE)
//   cluster/metadata/RepositoriesMetadata.java, RepositoryMetadata.java
//   script/ScriptMetadata.java, script/StoredScriptSource.java
//   ingest/IngestMetadata.java, ingest/PipelineConfiguration.java
//   common/io/stream/VersionedNamedWriteable.java (writeVersionedWriteables)
//   cluster/metadata/StreamsMetadata.java (StreamInput constructor, writeTo)
//   cluster/metadata/DesiredNodesMetadata.java, DesiredNodes.java,
//     DesiredNode.java, DesiredNodeWithStatus.java (readFrom, writeTo)
//   common/unit/ByteSizeValue.java, common/unit/Processors.java
//
// The cluster state's metadata as the transport protocol carries it on a
// multi-project stream: the cluster-wide part, then the default project
// with its mappings (once each, by SHA-256), indices, legacy templates and
// customs. The customs are named writeables; those this node models are
// below, any other is refused when read (Elasticsearch refuses a name its
// registry does not hold) and cannot be written.
//
// Maps Elasticsearch keeps as HashMaps or ImmutableOpenMaps (the customs,
// the templates, the scripts, the pipelines) iterate in a per-JVM hash
// order there; here they are written in the order the model holds them.

use std::collections::BTreeMap;

use es_codec::index_metadata::{mapping_sha256, AliasMetadata, IndexMetadata, SettingValue};
use es_codec::stream::{Generic, Result, StreamError, StreamIn, StreamOut};

use crate::index_metadata::{read_index_metadata, read_mapping, read_settings, write_index_metadata, write_mapping, write_settings};
use crate::data_stream_metadata::{read_data_streams, write_data_streams, DataStream, DataStreamAlias};
use crate::routing_table::Index;
use crate::template_metadata::{read_component_templates, read_index_templates, read_nullable_settings, write_component_templates, write_index_templates, write_nullable_settings};
use crate::version::TransportVersion;

fn err<T>(message: impl Into<String>) -> Result<T> {
    Err(StreamError(message.into()))
}

/// ProjectId.DEFAULT
pub const DEFAULT_PROJECT: &str = "default";

/// CoordinationMetadata
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Coordination {
    pub term: i64,
    pub last_committed_config: Vec<String>,
    pub last_accepted_config: Vec<String>,
    /// (node id, node name)
    pub voting_config_exclusions: Vec<(String, String)>,
}

impl Coordination {
    /// CoordinationMetadata(StreamInput)
    pub fn read(input: &mut StreamIn<'_>) -> Result<Coordination> {
        let term = input.read_long()?;
        let last_committed_config = input.read_string_collection()?;
        let last_accepted_config = input.read_string_collection()?;
        let n = input.read_count()?;
        let mut voting_config_exclusions = Vec::with_capacity(n);
        for _ in 0..n {
            voting_config_exclusions.push((input.read_string()?, input.read_string()?));
        }
        Ok(Coordination { term, last_committed_config, last_accepted_config, voting_config_exclusions })
    }

    /// CoordinationMetadata.writeTo
    pub fn write(&self, out: &mut StreamOut) {
        out.write_long(self.term);
        out.write_string_collection(&self.last_committed_config);
        out.write_string_collection(&self.last_accepted_config);
        out.write_vint(self.voting_config_exclusions.len() as i32);
        for (id, name) in &self.voting_config_exclusions {
            out.write_string(id);
            out.write_string(name);
        }
    }
}

/// IndexGraveyard.Tombstone: a deleted index and when it was deleted
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tombstone {
    pub index: Index,
    pub delete_date_millis: i64,
}

/// IndexTemplateMetadata: a legacy index template
#[derive(Debug, Clone, PartialEq)]
pub struct LegacyTemplate {
    pub name: String,
    pub order: i32,
    pub patterns: Vec<String>,
    /// flat settings; a null value is kept
    pub settings: BTreeMap<String, Option<SettingValue>>,
    /// (type, uncompressed mapping source `{"<type>": {...}}`)
    pub mappings: Vec<(String, Vec<u8>)>,
    pub aliases: Vec<(String, AliasMetadata)>,
    pub version: Option<i32>,
}

/// RepositoryMetadata
#[derive(Debug, Clone, PartialEq)]
pub struct Repository {
    pub name: String,
    pub uuid: String,
    pub repo_type: String,
    /// flat settings; a null value is kept
    pub settings: BTreeMap<String, Option<SettingValue>>,
    pub generation: i64,
    pub pending_generation: i64,
}

/// A stored script (its id and StoredScriptSource)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredScript {
    pub id: String,
    pub lang: String,
    pub source: String,
    /// the options: a HashMap<String, String>
    pub options: Vec<(String, String)>,
}

/// PipelineConfiguration: the pipeline's id and its config, the
/// LinkedHashMap its parser builds (written as a generic value)
#[derive(Debug, Clone, PartialEq)]
pub struct Pipeline {
    pub id: String,
    pub config: Generic,
}

/// The project customs this node models (Metadata.ProjectCustom)
#[derive(Debug, Clone)]
pub enum ProjectCustom {
    /// IndexGraveyard ("index-graveyard")
    IndexGraveyard(Vec<Tombstone>),
    /// IngestMetadata ("ingest")
    Ingest(Vec<Pipeline>),
    /// ScriptMetadata ("stored_scripts")
    StoredScripts(Vec<StoredScript>),
    /// RepositoriesMetadata ("repositories")
    Repositories(Vec<Repository>),
    /// ComponentTemplateMetadata ("component_template")
    ComponentTemplates(Vec<(String, es_index::templates::ComponentTemplate)>),
    /// ComposableIndexTemplateMetadata ("index_template")
    IndexTemplates(Vec<(String, es_index::index_templates::ComposableIndexTemplate)>),
    /// DataStreamMetadata ("data_stream"): the data streams and aliases
    DataStreams(Vec<DataStream>, Vec<DataStreamAlias>),
    /// StreamsMetadata ("streams")
    Streams { logs_enabled: bool, logs_ecs_enabled: bool, logs_otel_enabled: bool },
}

/// The cluster customs this node models (Metadata.ClusterCustom)
#[derive(Debug, Clone, PartialEq)]
pub enum ClusterCustom {
    /// DesiredNodesMetadata ("desired_nodes"): the latest desired nodes
    DesiredNodes(es_index::desired_nodes::DesiredNodes),
    /// ClusterPersistentTasksCustomMetadata ("cluster_persistent_tasks")
    PersistentTasks(es_index::persistent_tasks::ClusterPersistentTasks),
}

impl ClusterCustom {
    /// getWriteableName
    pub fn name(&self) -> &'static str {
        match self {
            ClusterCustom::DesiredNodes(_) => "desired_nodes",
            ClusterCustom::PersistentTasks(_) => es_index::persistent_tasks::TYPE,
        }
    }

    /// DesiredNodesMetadata.writeTo: DesiredNodes.writeTo;
    /// PersistentTasks.doWriteTo
    fn write(&self, out: &mut StreamOut, version: TransportVersion) -> Result<()> {
        match self {
            ClusterCustom::PersistentTasks(t) => write_persistent_tasks(t, out)?,
            ClusterCustom::DesiredNodes(d) => {
                if !version.supports(TransportVersion::from_name("remove_desired_node_version")) {
                    return err(format!("desired nodes for transport version [{version}] are not supported yet"));
                }
                out.write_string(&d.history_id);
                out.write_long(d.version);
                out.write_vint(d.nodes.len() as i32);
                for n in &d.nodes {
                    // DesiredNode.writeTo
                    let node = &n.node;
                    write_nullable_settings(&node.settings, out);
                    match node.processors {
                        Some(p) => {
                            out.write_bool(true);
                            out.write_double(p);
                        }
                        None => out.write_bool(false),
                    }
                    match &node.processors_range {
                        Some(r) => {
                            out.write_bool(true);
                            out.write_double(r.min);
                            match r.max {
                                Some(max) => {
                                    out.write_bool(true);
                                    out.write_double(max);
                                }
                                None => out.write_bool(false),
                            }
                        }
                        None => out.write_bool(false),
                    }
                    write_byte_size(&node.memory, out, version);
                    write_byte_size(&node.storage, out, version);
                    out.write_short(n.status as i16);
                }
            }
        }
        Ok(())
    }

    /// readNamedWriteable(Metadata.ClusterCustom.class, name)
    fn read(name: &str, input: &mut StreamIn<'_>, version: TransportVersion) -> Result<ClusterCustom> {
        use es_index::desired_nodes::{DesiredNode, DesiredNodeWithStatus, DesiredNodes, ProcessorsRange, Status};
        match name {
            "desired_nodes" => {
                if !version.supports(TransportVersion::from_name("remove_desired_node_version")) {
                    return err(format!("desired nodes of transport version [{version}] are not supported yet"));
                }
                let history_id = input.read_string()?;
                let nodes_version = input.read_long()?;
                let n = input.read_count()?;
                let mut nodes = Vec::with_capacity(n);
                let es = |e: es_index::errors::EsException| StreamError(e.reason);
                for _ in 0..n {
                    let settings = read_nullable_settings(input)?;
                    let processors = if input.read_bool()? { Some(input.read_double()?) } else { None };
                    let range = if input.read_bool()? {
                        let min = input.read_double()?;
                        let max = if input.read_bool()? { Some(input.read_double()?) } else { None };
                        Some(ProcessorsRange::new(min, max).map_err(es)?)
                    } else {
                        None
                    };
                    let memory = read_byte_size(input, version)?;
                    let storage = read_byte_size(input, version)?;
                    let status = match input.read_short()? {
                        0 => Status::Pending,
                        1 => Status::Actualized,
                        other => return err(format!("unknown desired node status [{other}]")),
                    };
                    nodes.push(DesiredNodeWithStatus { node: DesiredNode::new(settings, processors, range, memory, storage).map_err(es)?, status });
                }
                Ok(ClusterCustom::DesiredNodes(DesiredNodes::create(&history_id, nodes_version, nodes).map_err(es)?))
            }
            es_index::persistent_tasks::TYPE => Ok(ClusterCustom::PersistentTasks(read_persistent_tasks(input)?)),
            other => err(format!("the cluster custom [{other}] is not supported yet")),
        }
    }
}

/// PersistentTasks.doWriteTo: the last allocation id, then the tasks as a
/// map by id, each PersistentTask.writeTo. The params are a named
/// writeable: the health node task's have no body.
fn write_persistent_tasks(t: &es_index::persistent_tasks::ClusterPersistentTasks, out: &mut StreamOut) -> Result<()> {
    out.write_long(t.last_allocation_id);
    out.write_vint(t.tasks.len() as i32);
    for task in &t.tasks {
        if task.task_name != es_index::persistent_tasks::HEALTH_NODE_TASK {
            return err(format!("the params of the persistent task [{}] over the transport protocol are not supported yet", task.task_name));
        }
        out.write_string(&task.id);
        out.write_string(&task.id);
        out.write_long(task.allocation_id);
        out.write_string(&task.task_name);
        // writeNamedWriteable(params): the name, then HealthNodeTaskParams
        // (nothing)
        out.write_string(&task.task_name);
        // no state
        out.write_bool(false);
        out.write_optional_string(task.executor_node.as_deref());
        out.write_string(&task.explanation);
        out.write_optional_long(task.allocation_id_on_last_status_update);
    }
    Ok(())
}

/// ClusterPersistentTasksCustomMetadata(StreamInput)
fn read_persistent_tasks(input: &mut StreamIn<'_>) -> Result<es_index::persistent_tasks::ClusterPersistentTasks> {
    use es_index::persistent_tasks::{ClusterPersistentTasks, PersistentTask, HEALTH_NODE_TASK};
    let last_allocation_id = input.read_long()?;
    let n = input.read_vint()?;
    let mut tasks = Vec::new();
    for _ in 0..n.max(0) {
        input.read_string()?;
        let id = input.read_string()?;
        let allocation_id = input.read_long()?;
        let task_name = input.read_string()?;
        let params = input.read_string()?;
        if params != HEALTH_NODE_TASK {
            return err(format!("the params of the persistent task [{params}] are not supported yet"));
        }
        if input.read_bool()? {
            return err(format!("the state of the persistent task [{id}] is not supported yet"));
        }
        let executor_node = input.read_optional_string()?;
        let explanation = input.read_string()?;
        let allocation_id_on_last_status_update = input.read_optional_long()?;
        tasks.push(PersistentTask {
            id,
            task_name,
            params: es_codec::smile::SmileValue::Object(Vec::new()),
            allocation_id,
            executor_node,
            explanation,
            allocation_id_on_last_status_update,
        });
    }
    Ok(ClusterPersistentTasks { last_allocation_id, tasks })
}

/// ByteSizeValue.writeTo: the size (in bytes from the version that always
/// uses them), then the unit's ordinal
fn write_byte_size(v: &es_index::byte_size::ByteSizeValue, out: &mut StreamOut, version: TransportVersion) {
    if version.supports(TransportVersion::from_name("byte_size_value_always_uses_bytes")) {
        out.write_zlong(v.bytes);
    } else {
        out.write_zlong(v.bytes / v.desired_unit.to_bytes());
    }
    out.write_vint(v.desired_unit as i32);
}

/// ByteSizeValue.readFrom
fn read_byte_size(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<es_index::byte_size::ByteSizeValue> {
    use es_index::byte_size::Unit;
    let size = input.read_zlong()?;
    let unit = match input.read_vint()? {
        0 => Unit::Bytes,
        1 => Unit::Kb,
        2 => Unit::Mb,
        3 => Unit::Gb,
        4 => Unit::Tb,
        5 => Unit::Pb,
        other => return err(format!("unknown byte size unit ordinal [{other}]")),
    };
    let bytes = if version.supports(TransportVersion::from_name("byte_size_value_always_uses_bytes")) {
        size
    } else {
        size.checked_mul(unit.to_bytes()).ok_or_else(|| StreamError(format!("a byte size of [{size}] [{unit:?}] overflows")))?
    };
    Ok(es_index::byte_size::ByteSizeValue { bytes, desired_unit: unit })
}

impl PartialEq for ProjectCustom {
    fn eq(&self, other: &ProjectCustom) -> bool {
        use ProjectCustom::*;
        match (self, other) {
            (IndexGraveyard(a), IndexGraveyard(b)) => a == b,
            (Ingest(a), Ingest(b)) => a == b,
            (StoredScripts(a), StoredScripts(b)) => a == b,
            (Repositories(a), Repositories(b)) => a == b,
            (ComponentTemplates(a), ComponentTemplates(b)) => a == b,
            (DataStreams(a, x), DataStreams(b, y)) => a == b && x == y,
            (
                Streams { logs_enabled: a, logs_ecs_enabled: b, logs_otel_enabled: c },
                Streams { logs_enabled: x, logs_ecs_enabled: y, logs_otel_enabled: z },
            ) => (a, b, c) == (x, y, z),
            // ComposableIndexTemplate.equals: the content and the dates
            (IndexTemplates(a), IndexTemplates(b)) => {
                a.len() == b.len()
                    && a.iter().zip(b).all(|((n, x), (m, y))| {
                        n == m
                            && x.content_equals(y)
                            && x.created_date_millis == y.created_date_millis
                            && x.modified_date_millis == y.modified_date_millis
                    })
            }
            _ => false,
        }
    }
}

impl ProjectCustom {
    /// getWriteableName
    pub fn name(&self) -> &'static str {
        match self {
            ProjectCustom::IndexGraveyard(_) => "index-graveyard",
            ProjectCustom::Ingest(_) => "ingest",
            ProjectCustom::StoredScripts(_) => "stored_scripts",
            ProjectCustom::Repositories(_) => "repositories",
            ProjectCustom::ComponentTemplates(_) => "component_template",
            ProjectCustom::IndexTemplates(_) => "index_template",
            ProjectCustom::DataStreams(..) => "data_stream",
            ProjectCustom::Streams { .. } => "streams",
        }
    }

    /// The custom's writeTo (its name written before it)
    fn write(&self, out: &mut StreamOut, version: TransportVersion) -> Result<()> {
        match self {
            ProjectCustom::ComponentTemplates(templates) => write_component_templates(templates, out, version)?,
            ProjectCustom::IndexTemplates(templates) => write_index_templates(templates, out, version)?,
            ProjectCustom::DataStreams(streams, aliases) => write_data_streams(streams, aliases, out, version)?,
            ProjectCustom::Streams { logs_enabled, logs_ecs_enabled, logs_otel_enabled } => {
                out.write_bool(*logs_enabled);
                if version.supports(TransportVersion::from_name("stream_split_version")) {
                    out.write_bool(*logs_ecs_enabled);
                    out.write_bool(*logs_otel_enabled);
                }
            }
            ProjectCustom::IndexGraveyard(tombstones) => {
                out.write_vint(tombstones.len() as i32);
                for t in tombstones {
                    t.index.write(out);
                    out.write_long(t.delete_date_millis);
                }
            }
            ProjectCustom::Ingest(pipelines) => {
                out.write_vint(pipelines.len() as i32);
                for p in pipelines {
                    out.write_string(&p.id);
                    out.write_generic(&p.config);
                }
            }
            ProjectCustom::StoredScripts(scripts) => {
                out.write_vint(scripts.len() as i32);
                for s in scripts {
                    out.write_string(&s.id);
                    out.write_string(&s.lang);
                    out.write_string(&s.source);
                    out.write_generic(&Generic::Map {
                        linked: false,
                        entries: s.options.iter().map(|(k, v)| (Generic::String(k.clone()), Generic::String(v.clone()))).collect(),
                    });
                }
            }
            ProjectCustom::Repositories(repositories) => {
                out.write_vint(repositories.len() as i32);
                for r in repositories {
                    out.write_string(&r.name);
                    out.write_string(&r.uuid);
                    out.write_string(&r.repo_type);
                    write_nullable_settings(&r.settings, out);
                    out.write_long(r.generation);
                    out.write_long(r.pending_generation);
                }
            }
        }
        Ok(())
    }

    /// readNamedWriteable(Metadata.ProjectCustom.class, name)
    fn read(name: &str, input: &mut StreamIn<'_>, version: TransportVersion) -> Result<ProjectCustom> {
        Ok(match name {
            "component_template" => ProjectCustom::ComponentTemplates(read_component_templates(input, version)?),
            "index_template" => ProjectCustom::IndexTemplates(read_index_templates(input, version)?),
            "data_stream" => {
                let (streams, aliases) = read_data_streams(input, version)?;
                ProjectCustom::DataStreams(streams, aliases)
            }
            "streams" => {
                let logs_enabled = input.read_bool()?;
                let (logs_ecs_enabled, logs_otel_enabled) =
                    if version.supports(TransportVersion::from_name("stream_split_version")) { (input.read_bool()?, input.read_bool()?) } else { (false, false) };
                ProjectCustom::Streams { logs_enabled, logs_ecs_enabled, logs_otel_enabled }
            }
            "index-graveyard" => {
                let n = input.read_count()?;
                let mut tombstones = Vec::with_capacity(n);
                for _ in 0..n {
                    tombstones.push(Tombstone { index: Index::read(input)?, delete_date_millis: input.read_long()? });
                }
                ProjectCustom::IndexGraveyard(tombstones)
            }
            "ingest" => {
                let n = input.read_count()?;
                let mut pipelines = Vec::with_capacity(n);
                for _ in 0..n {
                    let id = input.read_string()?;
                    let config = input.read_generic()?;
                    if !matches!(config, Generic::Map { .. }) {
                        return err(format!("the config of pipeline [{id}] is not a map"));
                    }
                    pipelines.push(Pipeline { id, config });
                }
                ProjectCustom::Ingest(pipelines)
            }
            "stored_scripts" => {
                let n = input.read_count()?;
                let mut scripts = Vec::with_capacity(n);
                for _ in 0..n {
                    let id = input.read_string()?;
                    let lang = input.read_string()?;
                    let source = input.read_string()?;
                    let options = match input.read_generic()? {
                        Generic::Map { entries, .. } => entries
                            .into_iter()
                            .map(|(k, v)| match (k, v) {
                                (Generic::String(k), Generic::String(v)) => Ok((k, v)),
                                _ => err(format!("the options of script [{id}] are not strings")),
                            })
                            .collect::<Result<Vec<_>>>()?,
                        Generic::Null => Vec::new(),
                        _ => return err(format!("the options of script [{id}] are not a map")),
                    };
                    scripts.push(StoredScript { id, lang, source, options });
                }
                ProjectCustom::StoredScripts(scripts)
            }
            "repositories" => {
                let n = input.read_count()?;
                let mut repositories = Vec::with_capacity(n);
                for _ in 0..n {
                    let name = input.read_string()?;
                    let uuid = input.read_string()?;
                    let repo_type = input.read_string()?;
                    let settings = read_nullable_settings(input)?;
                    repositories.push(Repository {
                        name,
                        uuid,
                        repo_type,
                        settings,
                        generation: input.read_long()?,
                        pending_generation: input.read_long()?,
                    });
                }
                ProjectCustom::Repositories(repositories)
            }
            other => return err(format!("the project custom [{other}] is not supported yet")),
        })
    }
}

/// ProjectMetadata: the default project's part of the metadata
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Project {
    pub indices: Vec<IndexMetadata>,
    pub templates: Vec<LegacyTemplate>,
    pub customs: Vec<ProjectCustom>,
}

/// Metadata
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Metadata {
    pub version: i64,
    pub cluster_uuid: String,
    pub cluster_uuid_committed: bool,
    pub coordination: Coordination,
    pub transient_settings: BTreeMap<String, SettingValue>,
    pub persistent_settings: BTreeMap<String, SettingValue>,
    /// the hashes of consistent settings (a HashMap)
    pub hashes_of_consistent_settings: Vec<(String, String)>,
    /// the cluster customs (a HashMap: in the order of their names' hashes)
    pub cluster_customs: Vec<ClusterCustom>,
    pub project: Project,
}

fn multi_project() -> TransportVersion {
    TransportVersion::from_name("multi_project")
}

fn project_reserved_state_move_to_registry() -> TransportVersion {
    TransportVersion::from_name("project_reserved_state_move_to_registry")
}

fn project_metadata_settings() -> TransportVersion {
    TransportVersion::from_name("project_metadata_settings")
}

fn cluster_state_projects_settings() -> TransportVersion {
    TransportVersion::from_name("cluster_state_projects_settings")
}

impl LegacyTemplate {
    /// IndexTemplateMetadata.writeTo
    fn write(&self, out: &mut StreamOut) {
        out.write_string(&self.name);
        out.write_int(self.order);
        out.write_string_collection(&self.patterns);
        write_nullable_settings(&self.settings, out);
        out.write_vint(self.mappings.len() as i32);
        for (ty, source) in &self.mappings {
            out.write_string(ty);
            // CompressedXContent.writeTo
            out.write_string(&mapping_sha256(source));
            out.write_byte_array(&es_codec::index_metadata::compress(source));
        }
        out.write_vint(self.aliases.len() as i32);
        for (name, alias) in &self.aliases {
            crate::index_metadata::write_alias(name, alias, out);
        }
        out.write_optional_vint(self.version);
    }

    /// IndexTemplateMetadata.readFrom
    fn read(input: &mut StreamIn<'_>) -> Result<LegacyTemplate> {
        let name = input.read_string()?;
        let order = input.read_int()?;
        let patterns = input.read_string_collection()?;
        let settings = read_nullable_settings(input)?;
        let n = input.read_count()?;
        let mut mappings = Vec::with_capacity(n);
        for _ in 0..n {
            let ty = input.read_string()?;
            mappings.push((ty, crate::index_metadata::read_compressed(input)?));
        }
        let n = input.read_count()?;
        let mut aliases = Vec::with_capacity(n);
        for _ in 0..n {
            aliases.push(crate::index_metadata::read_alias(input)?);
        }
        let version = input.read_optional_vint()?;
        Ok(LegacyTemplate { name, order, patterns, settings, mappings, aliases, version })
    }
}

impl Metadata {
    /// Metadata.writeTo on a multi-project stream
    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) -> Result<()> {
        if !version.supports(multi_project()) {
            return err(format!("writing the metadata for transport version [{version}] is not supported yet"));
        }
        out.write_long(self.version);
        out.write_string(&self.cluster_uuid);
        out.write_bool(self.cluster_uuid_committed);
        self.coordination.write(out);
        write_settings(&self.transient_settings, out);
        write_settings(&self.persistent_settings, out);
        out.write_generic(&Generic::Map {
            linked: false,
            entries: self
                .hashes_of_consistent_settings
                .iter()
                .map(|(k, v)| (Generic::String(k.clone()), Generic::String(v.clone())))
                .collect(),
        });
        out.write_vint(self.cluster_customs.len() as i32);
        for c in &self.cluster_customs {
            out.write_string(c.name());
            c.write(out, version)?;
        }
        // the reserved state
        out.write_vint(0);
        // the projects: the default one
        out.write_vint(1);
        out.write_string(DEFAULT_PROJECT);
        // ProjectMetadata.writeTo
        let p = &self.project;
        out.write_string(DEFAULT_PROJECT);
        let mut mappings = BTreeMap::new();
        for md in &p.indices {
            if let Some(source) = &md.mapping {
                mappings.insert(mapping_sha256(source), source.as_slice());
            }
        }
        out.write_vint(mappings.len() as i32);
        for source in mappings.values() {
            write_mapping(source, out)?;
        }
        out.write_vint(p.indices.len() as i32);
        for md in &p.indices {
            write_index_metadata(md, out, version, true)?;
        }
        out.write_vint(p.templates.len() as i32);
        for t in &p.templates {
            t.write(out);
        }
        // VersionedNamedWriteable.writeVersionedWriteables: every custom
        // here is readable from the minimum compatible version on
        out.write_vint(p.customs.len() as i32);
        for c in &p.customs {
            out.write_string(c.name());
            c.write(out, version)?;
        }
        if !version.supports(project_reserved_state_move_to_registry()) {
            out.write_vint(0);
        }
        if version.supports(project_metadata_settings()) && !version.supports(cluster_state_projects_settings()) {
            out.write_vint(0);
        }
        Ok(())
    }

    /// Metadata.readFrom on a multi-project stream: one project, the
    /// default, and no cluster customs or reserved state.
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<Metadata> {
        if !version.supports(multi_project()) {
            return err(format!("reading the metadata of transport version [{version}] is not supported yet"));
        }
        let md_version = input.read_long()?;
        let cluster_uuid = input.read_string()?;
        let cluster_uuid_committed = input.read_bool()?;
        let coordination = Coordination::read(input)?;
        let transient_settings = read_settings(input, "transient settings")?;
        let persistent_settings = read_settings(input, "persistent settings")?;
        let hashes_of_consistent_settings = match input.read_generic()? {
            Generic::Map { entries, .. } => entries
                .into_iter()
                .map(|(k, v)| match (k, v) {
                    (Generic::String(k), Generic::String(v)) => Ok((k, v)),
                    _ => err("a hash of consistent settings that is not a string"),
                })
                .collect::<Result<Vec<_>>>()?,
            _ => return err("the hashes of consistent settings are not a map"),
        };
        let mut cluster_customs = Vec::new();
        for _ in 0..input.read_count()? {
            let name = input.read_string()?;
            cluster_customs.push(ClusterCustom::read(&name, input, version)?);
        }
        if input.read_vint()? != 0 {
            return err("reserved cluster state is not supported yet");
        }
        let projects = input.read_vint()?;
        let mut project = None;
        for _ in 0..projects.max(0) {
            let key = input.read_string()?;
            let id = input.read_string()?;
            if key != DEFAULT_PROJECT || id != DEFAULT_PROJECT || project.is_some() {
                return err(format!("the project [{id}] is not supported yet"));
            }
            let mut mappings = BTreeMap::new();
            for _ in 0..input.read_count()? {
                let source = read_mapping(input)?;
                mappings.insert(mapping_sha256(&source), source);
            }
            let mut p = Project::default();
            for _ in 0..input.read_count()? {
                let lookup = (!mappings.is_empty()).then_some(&mappings);
                p.indices.push(read_index_metadata(input, version, lookup)?);
            }
            for _ in 0..input.read_count()? {
                p.templates.push(LegacyTemplate::read(input)?);
            }
            for _ in 0..input.read_count()? {
                let name = input.read_string()?;
                p.customs.push(ProjectCustom::read(&name, input, version)?);
            }
            if !version.supports(project_reserved_state_move_to_registry()) && input.read_vint()? != 0 {
                return err("reserved project state is not supported yet");
            }
            if version.supports(project_metadata_settings()) && !version.supports(cluster_state_projects_settings()) && input.read_vint()? != 0 {
                return err("project settings are not supported yet");
            }
            project = Some(p);
        }
        Ok(Metadata {
            version: md_version,
            cluster_uuid,
            cluster_uuid_committed,
            coordination,
            transient_settings,
            persistent_settings,
            hashes_of_consistent_settings,
            cluster_customs,
            project: project.unwrap_or_default(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Metadata {
        let mut template_settings = BTreeMap::new();
        template_settings.insert("index.number_of_shards".to_string(), Some(SettingValue::Str("1".into())));
        template_settings.insert("index.unset".to_string(), None);
        let mut repo_settings = BTreeMap::new();
        repo_settings.insert("location".to_string(), Some(SettingValue::Str("/r".into())));
        let mut persistent = BTreeMap::new();
        persistent.insert("cluster.routing.allocation.enable".to_string(), SettingValue::Str("all".into()));
        persistent.insert("search.remote.c.seeds".to_string(), SettingValue::List(vec!["a:1".into(), "b:2".into()]));
        Metadata {
            version: 7,
            cluster_uuid: "cu".into(),
            cluster_uuid_committed: true,
            coordination: Coordination { term: 3, last_committed_config: vec!["n".into()], last_accepted_config: vec!["n".into()], voting_config_exclusions: vec![("x".into(), "y".into())] },
            transient_settings: BTreeMap::new(),
            persistent_settings: persistent,
            hashes_of_consistent_settings: vec![("k".into(), "h".into())],
            cluster_customs: vec![ClusterCustom::DesiredNodes(desired_nodes())],
            project: Project {
                indices: vec![],
                templates: vec![LegacyTemplate {
                    name: "t".into(),
                    order: 2,
                    patterns: vec!["t-*".into()],
                    settings: template_settings,
                    mappings: vec![("_doc".into(), br#"{"_doc":{"properties":{"f":{"type":"keyword"}}}}"#.to_vec())],
                    aliases: vec![],
                    version: Some(5),
                }],
                customs: vec![
                    ProjectCustom::IndexGraveyard(vec![Tombstone { index: Index { name: "gone".into(), uuid: "u1".into() }, delete_date_millis: 42 }]),
                    ProjectCustom::Ingest(vec![Pipeline {
                        id: "p".into(),
                        config: Generic::Map {
                            linked: true,
                            entries: vec![
                                (Generic::String("processors".into()), Generic::List(vec![])),
                                (Generic::String("version".into()), Generic::Int(3)),
                            ],
                        },
                    }]),
                    ProjectCustom::StoredScripts(vec![StoredScript {
                        id: "s".into(),
                        lang: "painless".into(),
                        source: "1".into(),
                        options: vec![("content_type".into(), "application/json".into())],
                    }]),
                    ProjectCustom::Streams { logs_enabled: true, logs_ecs_enabled: false, logs_otel_enabled: true },
                    ProjectCustom::ComponentTemplates(vec![("ct".into(), component_template())]),
                    ProjectCustom::IndexTemplates(vec![(
                        "it".into(),
                        es_index::index_templates::ComposableIndexTemplate {
                            index_patterns: vec!["it-*".into()],
                            template: Some(es_index::templates::Template {
                                mappings: Some(br#"{"_doc":{}}"#.to_vec()),
                                mappings_compressed: Some(es_codec::index_metadata::compress(br#"{"_doc":{}}"#)),
                                ..Default::default()
                            }),
                            composed_of: vec!["ct".into()],
                            priority: Some(10),
                            version: None,
                            meta: Some(serde_json::json!({"a": {"b": 1}})),
                            data_stream: Some(es_index::index_templates::DataStreamTemplate { hidden: false, allow_custom_routing: true }),
                            allow_auto_create: Some(false),
                            ignore_missing_component_templates: Some(vec!["missing".into()]),
                            deprecated: None,
                            registry_installed: false,
                            created_date_millis: Some(1),
                            modified_date_millis: Some(2),
                            unmodelled: None,
                        },
                    )]),
                    ProjectCustom::DataStreams(
                        vec![data_stream()],
                        vec![DataStreamAlias {
                            name: "dsa".into(),
                            data_streams: vec!["ds".into()],
                            write_data_stream: Some("ds".into()),
                            filters: vec![("ds".into(), br#"{"term":{"f":"a"}}"#.to_vec())],
                        }],
                    ),
                    ProjectCustom::Repositories(vec![Repository {
                        name: "r".into(),
                        uuid: "ru".into(),
                        repo_type: "fs".into(),
                        settings: repo_settings,
                        generation: 4,
                        pending_generation: 4,
                    }]),
                ],
            },
        }
    }

    fn desired_nodes() -> es_index::desired_nodes::DesiredNodes {
        use es_index::byte_size::{ByteSizeValue, Unit};
        use es_index::desired_nodes::{DesiredNode, DesiredNodeWithStatus, DesiredNodes, ProcessorsRange, Status};
        let node = |name: &str, processors: Option<f64>, range: Option<ProcessorsRange>| {
            let mut settings = BTreeMap::new();
            settings.insert("node.name".to_string(), Some(SettingValue::Str(name.into())));
            settings.insert("node.roles".to_string(), Some(SettingValue::List(vec!["data".into(), "master".into()])));
            DesiredNode::new(
                settings,
                processors,
                range,
                ByteSizeValue { bytes: 2 << 30, desired_unit: Unit::Gb },
                ByteSizeValue { bytes: 1536, desired_unit: Unit::Bytes },
            )
            .unwrap()
        };
        DesiredNodes::create(
            "h1",
            4,
            vec![
                DesiredNodeWithStatus { node: node("a", Some(2.5), None), status: Status::Actualized },
                DesiredNodeWithStatus { node: node("b", None, Some(ProcessorsRange::new(1.0, Some(4.0)).unwrap())), status: Status::Pending },
            ],
        )
        .unwrap()
    }

    fn data_stream() -> DataStream {
        use crate::data_stream_metadata::{AutoShardingEvent, FailureStore, Lifecycle};
        use es_index::lifecycle_template::{DownsamplingRound, SamplingMethod};
        use es_index::rollover::TimeValue;
        let days = |d| TimeValue { duration: d, nanos_per_unit: 86_400_000_000_000 };
        let mut settings = BTreeMap::new();
        settings.insert("index.number_of_shards".to_string(), SettingValue::Str("2".into()));
        DataStream {
            name: "ds".into(),
            indices: vec![Index { name: ".ds-ds-1".into(), uuid: "u1".into() }, Index { name: ".ds-ds-2".into(), uuid: "u2".into() }],
            generation: 2,
            metadata: Some(serde_json::json!({"m": 1})),
            hidden: false,
            replicated: false,
            system: false,
            allow_custom_routing: true,
            index_mode: Some("time_series".into()),
            lifecycle: Some(Lifecycle {
                enabled: true,
                data_retention: Some(days(30)),
                downsampling: Some(vec![DownsamplingRound::new(days(1), "10m".into()).unwrap()]),
                downsampling_method: Some(SamplingMethod::Aggregate),
                frozen_after: None,
            }),
            failure_indices: vec![Index { name: ".fs-ds-3".into(), uuid: "u3".into() }],
            rollover_on_write: false,
            auto_sharding: Some(AutoShardingEvent { trigger_index_name: ".ds-ds-2".into(), target_number_of_shards: 3, timestamp_millis: 99 }),
            failure_rollover_on_write: false,
            failure_auto_sharding: None,
            failure_store: Some(FailureStore {
                enabled: Some(true),
                lifecycle: Some(Lifecycle { enabled: true, data_retention: Some(days(3)), downsampling: None, downsampling_method: None, frozen_after: None }),
            }),
            settings,
            mappings: b"{}".to_vec(),
            mappings_compressed: es_codec::index_metadata::compress(b"{}"),
        }
    }

    fn component_template() -> es_index::templates::ComponentTemplate {
        use es_index::data_stream_options::{FailureStoreTemplate, OptionsTemplate};
        use es_index::lifecycle_template::{DownsamplingRound, LifecycleTemplate, Resettable, SamplingMethod};
        use es_index::rollover::TimeValue;
        let days = |d| TimeValue { duration: d, nanos_per_unit: 86_400_000_000_000 };
        let mut settings = BTreeMap::new();
        settings.insert("index.number_of_replicas".to_string(), Some(SettingValue::Str("0".into())));
        let mut alias = AliasMetadata::default();
        alias.filter = Some(br#"{"term":{"f":"a"}}"#.to_vec());
        alias.is_hidden = Some(true);
        es_index::templates::ComponentTemplate {
            template: es_index::templates::Template {
                settings: Some(settings),
                mappings: Some(br#"{"_doc":{"properties":{"f":{"type":"keyword"}}}}"#.to_vec()),
                // as read back: the bytes received
                mappings_compressed: Some(es_codec::index_metadata::compress(br#"{"_doc":{"properties":{"f":{"type":"keyword"}}}}"#)),
                aliases: Some(vec![("al".into(), alias)]),
                lifecycle: Some(LifecycleTemplate {
                    enabled: true,
                    data_retention: Resettable::Value(days(7)),
                    downsampling: Resettable::Value(vec![DownsamplingRound::new(days(1), "1h".into()).unwrap()]),
                    downsampling_method: Resettable::Value(SamplingMethod::LastValue),
                    frozen_after: Resettable::Undefined,
                }),
                data_stream_options: Resettable::Value(OptionsTemplate {
                    failure_store: Resettable::Value(
                        FailureStoreTemplate::new(
                            Resettable::Value(true),
                            Resettable::Value(LifecycleTemplate {
                                enabled: true,
                                data_retention: Resettable::Reset,
                                downsampling: Resettable::Undefined,
                                downsampling_method: Resettable::Undefined,
                                frozen_after: Resettable::Undefined,
                            }),
                        )
                        .unwrap(),
                    ),
                }),
            },
            version: Some(3),
            meta: Some(serde_json::json!({"n": 5000000000i64, "x": 1.5, "l": [1, "a"]})),
            deprecated: Some(true),
            created_date_millis: Some(10),
            modified_date_millis: None,
        }
    }

    #[test]
    fn the_metadata_round_trips() {
        let version = TransportVersion::current();
        let md = sample();
        let mut out = StreamOut::new();
        md.write(&mut out, version).unwrap();
        let bytes = out.into_bytes();
        let mut input = StreamIn::new(&bytes);
        assert_eq!(Metadata::read(&mut input, version).unwrap(), md);
        assert_eq!(input.remaining(), 0);
    }

    #[test]
    fn an_unknown_custom_is_refused() {
        let version = TransportVersion::current();
        let mut md = sample();
        md.project.customs.clear();
        let mut out = StreamOut::new();
        md.write(&mut out, version).unwrap();
        let mut bytes = out.into_bytes();
        // the customs count (0, the last byte before the trailing fields)
        // becomes one custom named [x]
        let at = bytes.len() - if version.supports(project_reserved_state_move_to_registry()) { 1 } else { 2 };
        assert_eq!(bytes[at], 0);
        bytes.splice(at..at + 1, [1u8, 1, b'x']);
        let e = Metadata::read(&mut StreamIn::new(&bytes), version).unwrap_err();
        assert_eq!(e.0, "the project custom [x] is not supported yet");
    }
}
