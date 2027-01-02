// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   cluster/metadata/IndexNameExpressionResolver.java (concreteIndices,
//     resolveExpressionsToResources, validateResourceExpression,
//     checkForRemoteIndexExpression, notFoundException, shouldTrackConcreteIndex,
//     addIndex, ensureAliasOrIndexExists, resolveIndicesForDataStreamRelatedAbstraction,
//     WildcardExpressionResolver, DateMathExpressionResolver (resolveExpression),
//     SelectorResolver, combineSelector, isNoneExpression, concreteIndices,
//     resolvesToMoreThanOneIndex, resolveWriteIndexAbstraction,
//     resolveExpressions, indexAliases / filteringAliases, isAllIndices,
//     resolveSearchRouting, collectRoutings)
//   transport/RemoteClusterAware.java (isRemoteIndexName, getRemoteIndexExpressions)
//   rest/RestController.java (dispatchRequest: the system index access header),
//     rest/RestHandler.java and the handlers overriding allowSystemIndexAccessByDefault,
//     indices/SystemIndices.java (getSystemIndexAccessLevel)
//   action/support/IndexComponentSelector.java
//   cluster/metadata/ProjectMetadata.java (getConcrete*Indices, findDataStreams,
//     hasAlias, resolveWriteIndexRouting, resolveIndexRouting, resolveRouting,
//     rejectSingleIndexOperation, Builder.makeDsAliasAbstraction)
//   cluster/metadata/IndexAbstraction.java (isDataStreamRelated, Alias)
//   cluster/block/ClusterBlocks.java (indicesBlockedException and
//     indicesAllowReleaseResources over index names)
//   cluster/metadata/DataStream.java (getWriteIndex, getWriteIndex(IndexRequest, project))
//
// Index expressions to concrete index names, against the project view this
// node holds: the indices it serves (writable and read-only) and the data
// streams of an adopted cluster state.
//
// Where Elasticsearch collects wildcard matches into a HashSet of records
// whose hash includes an enum's identity hash, the order differs from one
// JVM to the next; this port takes those matches in name order.
//
// Not supported yet, each an explicit error: data stream aliases, system
// indices (their access rules), and date math placeholders in `<...>` names.

use std::collections::{BTreeMap, BTreeSet};

use es_codec::index_metadata::{AliasMetadata, IndexState, SettingValue};
use es_index::blocks::{indices_allow_release_resources, indices_blocked_exception, BlockLevel, ClusterBlock};
use es_index::errors::EsException;
use es_index::gateway::DataStreamInfo;
use serde_json::Value;

use crate::action::Node;
use crate::glob::{glob_match, is_match_all_pattern, is_simple_match_pattern, is_suffix_match_pattern};
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::settings_xcontent::Settings;

/// The index metadata the index APIs read.
#[derive(Clone, Debug)]
pub struct IndexMeta {
    pub name: String,
    pub uuid: String,
    pub open: bool,
    pub hidden: bool,
    pub system: bool,
    /// index.frozen (what ignore_throttled filters)
    pub frozen: bool,
    pub settings: Settings,
    /// the stored mapping source, `{"_doc": {...}}`
    pub mapping: Option<Value>,
    /// the aliases of the index
    pub aliases: BTreeMap<String, AliasMetadata>,
    /// the data stream the index belongs to
    pub data_stream: Option<String>,
    /// the UUID of its temporary closing block, while it has one
    pub closing_block: Option<String>,
}

/// IndexAbstraction.Alias
#[derive(Clone, Debug)]
pub struct AliasInfo {
    pub name: String,
    /// the indices it points to, by name
    pub indices: Vec<String>,
    /// the index with is_write_index=true, else the only index unless that
    /// one has is_write_index=false
    pub write_index: Option<String>,
    pub hidden: bool,
    /// all its indices are system indices
    pub system: bool,
    /// a data stream alias (IndexAbstraction.Alias of a DataStreamAlias:
    /// its indices are the backing indices of its data streams, its write
    /// index that of its write data stream)
    pub data_stream: bool,
    /// a data stream alias: its data streams, in its order
    pub data_streams: Vec<String>,
    /// a data stream alias: each data stream's filter (JSON)
    pub filters: Vec<(String, Vec<u8>)>,
}

impl AliasInfo {
    /// DataStreamAlias.getFilter
    pub fn data_stream_filter(&self, data_stream: &str) -> Option<&[u8]> {
        self.filters.iter().find(|(ds, _)| ds == data_stream).map(|(_, f)| f.as_slice())
    }

    /// DataStreamAlias.filteringRequired
    pub fn filtering_required(&self) -> bool {
        !self.filters.is_empty()
    }
}

/// ProjectMetadata as far as index expressions need it.
#[derive(Clone, Debug, Default)]
pub struct Project {
    pub indices: BTreeMap<String, IndexMeta>,
    pub data_streams: BTreeMap<String, DataStreamInfo>,
    /// index aliases and data stream aliases
    pub aliases: BTreeMap<String, AliasInfo>,
    /// the request comes from a node service with an origin
    /// (RestRequest::origin), which may access system indices
    /// (SystemIndexAccessLevel.ALL). An HTTP request (level NONE) reaches
    /// the historic system indices the server's descriptors define (with a
    /// deprecation warning); system data streams
    /// and net-new system indices, which no descriptor here creates, are
    /// refused. A REST handler that allows system index access by default
    /// gives its requests level ALL (`set_handler_system_access`).
    pub system_access: bool,
}

thread_local! {
    /// The thread context's _system_index_access_allowed header of the
    /// request this thread serves, as RestController.dispatchRequest puts
    /// it: true for a handler whose allowSystemIndexAccessByDefault holds.
    static HANDLER_SYSTEM_ACCESS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// RestController.dispatchRequest: the request's system index access, as
/// its handler allows it.
pub(crate) fn set_handler_system_access(allowed: bool) {
    HANDLER_SYSTEM_ACCESS.with(|c| c.set(allowed));
}

/// RestHandler.allowSystemIndexAccessByDefault of the handler serving
/// `api` (the server's handlers that override it, and the data streams
/// module's).
pub(crate) fn allows_system_index_access_by_default(api: &str) -> bool {
    matches!(
        api,
        "cluster.allocation_explain"
            | "cluster.health"
            | "cluster.reroute"
            | "cluster.state"
            | "features.reset_features"
            | "indices.shard_stores"
            | "indices.stats"
            | "indices.recovery"
            | "cat.aliases"
            | "cat.health"
            | "cat.indices"
            | "cat.segments"
            | "cat.shards"
            | "indices.explain_data_lifecycle"
            | "indices.get_data_lifecycle"
            | "indices.get_data_stream_options"
            | "indices.data_streams_stats"
            | "indices.get_data_stream"
    )
}

fn setting_is_true(settings: &Settings, key: &str) -> bool {
    matches!(settings.get(key), Some(SettingValue::Str(v)) if v == "true")
}

impl IndexMeta {
    /// IndexSettings.SLICE_ENABLED of the index
    pub fn slice_enabled(&self) -> bool {
        setting_is_true(&self.settings, es_index::settings::INDEX_SLICE_ENABLED)
    }

    /// The index's cluster blocks (from its state and index.blocks.*
    /// settings).
    pub fn blocks(&self) -> Vec<&'static ClusterBlock> {
        let mut blocks = es_index::blocks::index_blocks(!self.open, |k| match self.settings.get(k) {
            Some(SettingValue::Str(v)) => Some(v.as_str()),
            _ => None,
        });
        if self.closing_block.is_some() {
            blocks.insert(0, &es_index::blocks::INDEX_CLOSING_BLOCK);
        }
        blocks
    }

    /// The UUID of a block of the index (its temporary closing block's)
    pub fn block_uuid(&self, block: &ClusterBlock) -> Option<String> {
        if std::ptr::eq(block, &es_index::blocks::INDEX_CLOSING_BLOCK) {
            self.closing_block.clone()
        } else {
            None
        }
    }
}

impl Project {
    fn blocks_of(&self, names: &[String]) -> Vec<(String, Vec<&'static ClusterBlock>)> {
        names.iter().map(|n| (n.clone(), self.indices.get(n).map(IndexMeta::blocks).unwrap_or_default())).collect()
    }

    /// ClusterBlocks.indicesBlockedException over index names (a name that
    /// is no index has no block).
    pub fn check_blocks(&self, level: BlockLevel, names: &[String]) -> Result<(), EsException> {
        let blocks = self.blocks_of(names);
        let refs: Vec<(&str, &[&'static ClusterBlock])> = blocks.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect();
        indices_blocked_exception(level, &refs).map_or(Ok(()), Err)
    }

    /// ClusterBlocks.indicesAllowReleaseResources over index names.
    pub fn check_release_resources(&self, names: &[String]) -> Result<(), EsException> {
        let blocks = self.blocks_of(names);
        let refs: Vec<(&str, &[&'static ClusterBlock])> = blocks.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect();
        indices_allow_release_resources(&refs).map_or(Ok(()), Err)
    }

    /// The project of a node started on a data path.
    pub fn from_node(node: &Node) -> Result<Project, EsException> {
        let indices = node
            .indices
            .as_ref()
            .ok_or_else(|| EsException::not_supported("index metadata needs a node started with --data"))?;
        let mut project = Project { system_access: HANDLER_SYSTEM_ACCESS.with(|c| c.get()), ..Project::default() };
        for svc in indices.all() {
            let md = svc.metadata();
            let mapping = match &md.mapping {
                Some(bytes) => Some(serde_json::from_slice(bytes).map_err(|e| EsException::internal(e.to_string()))?),
                None => None,
            };
            project.indices.insert(
                md.name.clone(),
                IndexMeta {
                    name: md.name.clone(),
                    uuid: md.uuid().to_string(),
                    open: md.state == IndexState::Open,
                    hidden: setting_is_true(&md.settings, "index.hidden"),
                    system: md.system,
                    frozen: setting_is_true(&md.settings, "index.frozen"),
                    settings: md.settings.clone(),
                    mapping,
                    aliases: md.aliases.clone(),
                    data_stream: None,
                    closing_block: svc.closing_block(),
                },
            );
        }
        for (name, f) in indices.foreign() {
            let mut settings = Settings::new();
            if let Some(obj) = f.metadata.get("settings").and_then(Value::as_object) {
                for (k, v) in obj {
                    let value = match v {
                        Value::String(s) => SettingValue::Str(s.clone()),
                        Value::Array(items) => SettingValue::List(
                            items.iter().map(|i| i.as_str().map(str::to_string).unwrap_or_else(|| i.to_string())).collect(),
                        ),
                        other => SettingValue::Str(other.to_string()),
                    };
                    settings.insert(k.clone(), value);
                }
            }
            project.indices.insert(
                name.clone(),
                IndexMeta {
                    name: name.clone(),
                    uuid: f.uuid.clone(),
                    open: f.metadata.get("state").and_then(Value::as_str) != Some("close"),
                    hidden: setting_is_true(&settings, "index.hidden"),
                    system: f.metadata.get("system").and_then(Value::as_bool).unwrap_or(false),
                    frozen: setting_is_true(&settings, "index.frozen"),
                    settings,
                    mapping: f.mapping.clone(),
                    aliases: f.aliases.clone(),
                    data_stream: None,
                    closing_block: None,
                },
            );
        }
        let streams = indices.data_streams()?;
        for ds in streams.streams {
            for i in ds.indices.iter().chain(&ds.failure_indices) {
                if let Some(meta) = project.indices.get_mut(i) {
                    meta.data_stream = Some(ds.name.clone());
                }
            }
            project.data_streams.insert(ds.name.clone(), ds);
        }
        project.build_aliases(&streams.aliases);
        Ok(project)
    }

    /// ProjectMetadata.buildIndicesLookup for aliases: IndexAbstraction.Alias
    /// of each index alias, and of each data stream alias
    /// (makeDsAliasAbstraction).
    pub fn build_aliases(&mut self, data_stream_aliases: &[es_index::gateway::DataStreamAliasInfo]) {
        let mut aliases: BTreeMap<String, AliasInfo> = BTreeMap::new();
        // indices in name order: each alias lists them sorted
        for meta in self.indices.values() {
            for (alias, am) in &meta.aliases {
                let info = aliases.entry(alias.clone()).or_insert_with(|| AliasInfo {
                    name: alias.clone(),
                    indices: Vec::new(),
                    write_index: None,
                    hidden: am.is_hidden == Some(true),
                    system: true,
                    data_stream: false,
                    data_streams: Vec::new(),
                    filters: Vec::new(),
                });
                info.indices.push(meta.name.clone());
                if am.write_index == Some(true) {
                    info.write_index = Some(meta.name.clone());
                }
                info.system &= meta.system;
            }
        }
        for info in aliases.values_mut() {
            if info.write_index.is_none() && info.indices.len() == 1 {
                let only = &self.indices[&info.indices[0]];
                if only.aliases[&info.name].write_index.is_none() {
                    info.write_index = Some(only.name.clone());
                }
            }
        }
        for a in data_stream_aliases {
            let indices: Vec<String> =
                a.data_streams.iter().filter_map(|d| self.data_streams.get(d)).flat_map(|ds| ds.indices.iter().cloned()).collect();
            let write_index =
                a.write_data_stream.as_ref().and_then(|w| self.data_streams.get(w)).and_then(|ds| ds.indices.last().cloned());
            aliases.entry(a.name.clone()).or_insert_with(|| AliasInfo {
                name: a.name.clone(),
                indices,
                write_index,
                hidden: false,
                system: false,
                data_stream: true,
                data_streams: a.data_streams.clone(),
                filters: a.filters.clone(),
            });
        }
        self.aliases = aliases;
    }

    /// ProjectMetadata.hasAlias
    pub fn has_alias(&self, name: &str) -> bool {
        self.aliases.contains_key(name)
    }

    /// IndexNameExpressionResolver.hasIndexAbstraction (without date math):
    /// an index, data stream or alias of that name exists
    pub fn has_abstraction(&self, name: &str) -> bool {
        self.lookup(name).is_some()
    }

    /// IndexAbstraction.isSystem of the index, data stream or alias of
    /// that name (None: there is none)
    pub fn abstraction_is_system(&self, name: &str) -> Option<bool> {
        self.lookup(name).map(|a| a.is_system())
    }

    /// The data stream of that name, if there is one.
    pub(crate) fn data_stream(&self, name: &str) -> Option<&DataStreamInfo> {
        self.data_streams.get(name)
    }

    fn lookup(&self, name: &str) -> Option<Abstraction<'_>> {
        if let Some(i) = self.indices.get(name) {
            return Some(Abstraction::Index(i));
        }
        if let Some(ds) = self.data_streams.get(name) {
            return Some(Abstraction::DataStream(ds));
        }
        self.aliases.get(name).map(Abstraction::Alias)
    }

    /// whether an index, alias or data stream is named `name`
    /// (ProjectMetadata.getIndicesLookup().get(name) != null)
    pub(crate) fn lookup_exists(&self, name: &str) -> bool {
        self.lookup(name).is_some()
    }

    /// IndexAbstraction.getWriteIndex of the index, alias or data stream
    /// `name` names, when there is one
    pub(crate) fn write_index_meta(&self, name: &str) -> Option<&IndexMeta> {
        let write = match self.lookup(name)? {
            Abstraction::Index(meta) => return Some(meta),
            Abstraction::Alias(a) => a.write_index.clone()?,
            Abstraction::DataStream(ds) => ds.indices.last().cloned()?,
        };
        self.indices.get(&write)
    }

    /// IndexAbstraction.Alias.getFailureIndices: the failure indices of a
    /// data stream alias's data streams (an index alias has none)
    pub(crate) fn alias_failure_indices(&self, alias: &AliasInfo) -> Vec<String> {
        alias.data_streams.iter().filter_map(|d| self.data_streams.get(d)).flat_map(|ds| ds.failure_indices.iter().cloned()).collect()
    }

    /// getIndicesLookup().values(), in name order
    fn abstractions(&self) -> Vec<Abstraction<'_>> {
        let mut names: BTreeSet<&str> = self.indices.keys().map(String::as_str).collect();
        names.extend(self.data_streams.keys().map(String::as_str));
        names.extend(self.aliases.keys().map(String::as_str));
        names.into_iter().filter_map(|n| self.lookup(n)).collect()
    }
}

/// IndexAbstraction
#[derive(Clone, Copy)]
enum Abstraction<'p> {
    Index(&'p IndexMeta),
    DataStream(&'p DataStreamInfo),
    Alias(&'p AliasInfo),
}

impl Abstraction<'_> {
    fn name(&self) -> &str {
        match self {
            Abstraction::Index(i) => &i.name,
            Abstraction::DataStream(d) => &d.name,
            Abstraction::Alias(a) => &a.name,
        }
    }

    fn is_hidden(&self) -> bool {
        match self {
            Abstraction::Index(i) => i.hidden,
            Abstraction::DataStream(d) => d.hidden,
            Abstraction::Alias(a) => a.hidden,
        }
    }

    fn is_system(&self) -> bool {
        match self {
            Abstraction::Index(i) => i.system,
            Abstraction::DataStream(d) => d.system,
            Abstraction::Alias(a) => a.system && !a.data_stream,
        }
    }

    /// IndexAbstraction.isDataStreamRelated: a data stream and a data
    /// stream alias; a concrete index never is, backing indices included
    fn is_data_stream_related(&self) -> bool {
        match self {
            Abstraction::DataStream(_) => true,
            Abstraction::Alias(a) => a.data_stream,
            Abstraction::Index(_) => false,
        }
    }
}

/// The message of resolveWriteIndexAbstraction and concreteIndices
fn no_write_index(alias: &str) -> EsException {
    EsException::illegal_argument(format!(
        "no write index is defined for alias [{alias}]. The write index may be explicitly disabled using is_write_index=false or the alias points to multiple indices without one being designated as a write index"
    ))
}

fn system_not_supported(name: &str) -> EsException {
    EsException::not_supported(format!("[{name}] is a system data stream; system data streams are not supported yet"))
}

/// SystemResourceAccess: a system index that belongs to a data stream, which
/// an HTTP request may not reach (the historic ones it may)
fn is_system_data_stream_index(meta: &IndexMeta) -> bool {
    meta.system && meta.data_stream.is_some()
}

/// IndexComponentSelector
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Selector {
    Data,
    Failures,
}

impl Selector {
    pub(crate) fn is_failures(self) -> bool {
        self == Selector::Failures
    }

    fn by_key(key: &str) -> Option<Selector> {
        match key {
            "data" => Some(Selector::Data),
            "failures" => Some(Selector::Failures),
            _ => None,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Selector::Data => "data",
            Selector::Failures => "failures",
        }
    }
}

const SELECTOR_SEPARATOR: &str = "::";

/// combineSelector: the data selector is implied.
fn combine_selector(base: &str, selector: Option<Selector>) -> String {
    match selector {
        None | Some(Selector::Data) => base.to_string(),
        Some(s) => format!("{base}{SELECTOR_SEPARATOR}{}", s.key()),
    }
}

/// SelectorResolver.splitSelectorExpression + resolveAndValidateSelectorString.
pub(crate) fn split_selector(expression: &str) -> Result<(String, Option<Selector>), EsException> {
    let Some(pos) = expression.rfind(SELECTOR_SEPARATOR) else {
        return Ok((expression.to_string(), None));
    };
    let suffix = &expression[pos + SELECTOR_SEPARATOR.len()..];
    let selector = Selector::by_key(suffix).ok_or_else(|| {
        EsException::invalid_index_name(expression, &format!("invalid usage of :: separator, [{suffix}] is not a recognized selector"))
    })?;
    let base = &expression[..pos];
    if base.contains(SELECTOR_SEPARATOR) {
        return Err(EsException::invalid_index_name(
            expression,
            "Invalid usage of :: separator, only one :: separator is allowed per expression",
        ));
    }
    Ok((base.to_string(), Some(selector)))
}

/// UnsupportedSelectorException
fn unsupported_selector(expression: &str) -> EsException {
    EsException::new("unsupported_selector_exception", format!("Index component selectors are not supported in this context but found selector in expression [{expression}]"), 400)
}

/// A resolved resource: (name, selector), ResolvedExpression's equality.
type Resolved = (String, Option<Selector>);

struct Context<'p> {
    project: &'p Project,
    options: IndicesOptions,
    include_data_streams: bool,
    /// wildcards keep the aliases they match (resolveExpressions)
    preserve_aliases: bool,
    /// wildcards keep the data streams they match (resolveExpressions'
    /// preserveDataStreams)
    preserve_data_streams: bool,
}

impl Context<'_> {
    /// ResolvedExpression(name, options): the data selector when selectors
    /// are allowed
    fn default_selector(&self) -> Option<Selector> {
        self.options.allow_selectors.then_some(Selector::Data)
    }

    /// SelectorResolver.parseExpression
    fn parse_expression(&self, expression: &str) -> Result<Resolved, EsException> {
        let (base, selector) = split_selector(expression)?;
        if self.options.allow_selectors {
            Ok((base, Some(selector.unwrap_or(Selector::Data))))
        } else {
            if selector.is_some() {
                return Err(unsupported_selector(expression));
            }
            Ok((base, None))
        }
    }

    /// SelectorResolver.selectorsValidatedAndMatchesPredicate
    fn matches_after_selector(&self, expression: &str, predicate: impl Fn(&str) -> bool) -> Result<bool, EsException> {
        let (base, selector) = split_selector(expression)?;
        if !self.options.allow_selectors && selector.is_some() {
            return Err(unsupported_selector(expression));
        }
        Ok(predicate(&base))
    }

    /// SelectorResolver.parseMatchAllToSelector
    fn match_all_selector(&self, expression: &str) -> Result<Option<Selector>, EsException> {
        let (_, selector) = split_selector(expression)?;
        if self.options.allow_selectors {
            Ok(Some(selector.unwrap_or(Selector::Data)))
        } else {
            if selector.is_some() {
                return Err(unsupported_selector(expression));
            }
            Ok(None)
        }
    }

    fn include_regular(&self, selector: Option<Selector>) -> bool {
        !self.options.allow_selectors || selector.is_none_or(|s| s == Selector::Data)
    }

    fn include_failures(&self, selector: Option<Selector>) -> bool {
        if self.options.allow_selectors {
            selector == Some(Selector::Failures)
        } else {
            self.options.include_failure_indices
        }
    }
}

/// notFoundException(String... indexExpressions)
fn not_found(expressions: &[String]) -> EsException {
    match expressions {
        [] => EsException::index_not_found_because("_all", "no indices exist"),
        [one] if one == "_all" => EsException::index_not_found_because("_all", "no indices exist"),
        [one] => EsException::index_not_found(one),
        many => EsException::index_expressions_not_found(many),
    }
}

/// IndexNameExpressionResolver.concreteIndexNames for a request: the
/// concrete index names in resolution order, without duplicates.
pub fn concrete_index_names(
    project: &Project,
    options: IndicesOptions,
    include_data_streams: bool,
    expressions: &[String],
) -> Result<Vec<String>, EsException> {
    let ctx = Context { project, options, include_data_streams, preserve_aliases: false, preserve_data_streams: false };
    let resources = resolve_expressions_to_resources(&ctx, expressions)?;
    let mut result: Vec<String> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut add = |name: &str, result: &mut Vec<String>| {
        if seen.insert(name.to_string()) {
            result.push(name.to_string());
        }
    };
    for (resource, selector) in &resources {
        let abstraction = project.lookup(resource).expect("resolved resources exist");
        // resolvesToMoreThanOneIndex
        if !options.allow_alias_to_multiple_indices {
            let indices: Vec<&str> = match abstraction {
                Abstraction::Alias(a) if a.data_stream => {
                    let mut count = 0;
                    for ds in a.data_streams.iter().filter_map(|d| project.data_streams.get(d)) {
                        if ctx.include_regular(*selector) {
                            count += ds.indices.len();
                        }
                        if ctx.include_failures(*selector) {
                            count += ds.failure_indices.len();
                        }
                    }
                    if count > 1 {
                        return Err(EsException::illegal_argument(format!(
                            "alias [{resource}] has more than one index associated with it [{}], can't execute a single index op",
                            a.indices.join(", ")
                        )));
                    }
                    Vec::new()
                }
                Abstraction::Alias(a) => a.indices.iter().map(String::as_str).collect(),
                Abstraction::DataStream(ds) => {
                    let mut count = 0;
                    if ctx.include_regular(*selector) {
                        count += ds.indices.len();
                    }
                    if ctx.include_failures(*selector) {
                        count += ds.failure_indices.len();
                    }
                    if count > 1 {
                        return Err(EsException::illegal_argument(format!(
                            "data stream [{resource}] has more than one index associated with it [{}], can't execute a single index op",
                            ds.indices.join(", ")
                        )));
                    }
                    Vec::new()
                }
                Abstraction::Index(_) => Vec::new(),
            };
            if indices.len() > 1 {
                return Err(EsException::illegal_argument(format!(
                    "alias [{resource}] has more than one index associated with it [{}], can't execute a single index op",
                    indices.join(", ")
                )));
            }
        }
        match abstraction {
            // resolveIndicesForDataStreamRelatedAbstraction
            Abstraction::Alias(a) if a.data_stream => {
                if ctx.include_regular(*selector) {
                    for i in &a.indices {
                        if should_track_concrete_index(&ctx, i)? {
                            add(i, &mut result);
                        }
                    }
                }
                if ctx.include_failures(*selector) {
                    for i in &project.alias_failure_indices(a) {
                        if should_track_concrete_index(&ctx, i)? {
                            add(i, &mut result);
                        }
                    }
                }
            }
            Abstraction::Alias(a) => {
                for i in &a.indices {
                    if should_track_concrete_index(&ctx, i)? {
                        add(i, &mut result);
                    }
                }
            }
            Abstraction::DataStream(ds) => {
                // resolveIndicesForDataStreamRelatedAbstraction
                if ctx.include_regular(*selector) {
                    for i in &ds.indices {
                        if should_track_concrete_index(&ctx, i)? {
                            add(i, &mut result);
                        }
                    }
                }
                if ctx.include_failures(*selector) {
                    for i in &ds.failure_indices {
                        if should_track_concrete_index(&ctx, i)? {
                            add(i, &mut result);
                        }
                    }
                }
            }
            Abstraction::Index(meta) => {
                // a backing index resolves to itself; it has no failure
                // indices of its own
                if (!meta.data_stream.is_some() || ctx.include_regular(*selector)) && should_track_concrete_index(&ctx, &meta.name)? {
                    add(&meta.name, &mut result);
                }
            }
        }
    }
    if !options.allow_no_indices && result.is_empty() {
        return Err(not_found(expressions));
    }
    check_system_index_access(project, &result)?;
    Ok(result)
}

/// SystemResourceAccess.checkSystemIndexAccess: concrete system indices
/// the request may not access. Historic ones are a deprecation warning
/// (sorted by name); a backing index of a system data stream fails.
fn check_system_index_access(project: &Project, concrete: &[String]) -> Result<(), EsException> {
    if project.system_access {
        return Ok(());
    }
    let mut historic: Vec<&str> = Vec::new();
    let mut data_stream_index = None;
    for name in concrete {
        match project.indices.get(name) {
            Some(meta) if is_system_data_stream_index(meta) => data_stream_index = data_stream_index.or(Some(name)),
            Some(meta) if meta.system => historic.push(name),
            _ => {}
        }
    }
    if !historic.is_empty() {
        historic.sort_unstable();
        es_data::header_warning::add_warning(&format!(
            "this request accesses system indices: [{}], but in a future major version, direct access to system indices \
             will be prevented by default",
            historic.join(", ")
        ));
    }
    match data_stream_index {
        Some(name) => Err(system_not_supported(name)),
        None => Ok(()),
    }
}

/// shouldTrackConcreteIndex + addIndex
fn should_track_concrete_index(ctx: &Context, name: &str) -> Result<bool, EsException> {
    let meta = ctx.project.indices.get(name).ok_or_else(|| {
        EsException::internal(format!("data stream member [{name}] is not an index of the cluster state"))
    })?;
    if !meta.open {
        if ctx.options.forbid_closed_indices() && !ctx.options.ignore_unavailable {
            return Err(EsException::index_closed(&meta.name, &meta.uuid));
        }
        return Ok(!ctx.options.forbid_closed_indices() && add_index(ctx, meta));
    }
    Ok(add_index(ctx, meta))
}

/// addIndex: ignore_throttled skips frozen indices
fn add_index(ctx: &Context, meta: &IndexMeta) -> bool {
    !ctx.options.ignore_throttled || !meta.frozen
}

/// resolveExpressionsToResources
fn resolve_expressions_to_resources(ctx: &Context, expressions: &[String]) -> Result<Vec<Resolved>, EsException> {
    let expand = ctx.options.expand_wildcard_expressions();
    if !expand {
        if expressions.is_empty() || (expressions.len() == 1 && ctx.matches_after_selector(&expressions[0], |s| s == "_all")?) {
            return Ok(Vec::new());
        }
    } else if expressions.is_empty()
        || (expressions.len() == 1 && ctx.matches_after_selector(&expressions[0], |s| s == "_all" || is_match_all_pattern(s))?)
    {
        let selector = match expressions {
            [one] => ctx.match_all_selector(one)?,
            _ => ctx.default_selector(),
        };
        return resolve_all(ctx, selector);
    } else if expressions.len() == 2 && expressions[0] == "*" && expressions[1] == "-*" {
        // isNoneExpression
        return Ok(Vec::new());
    }

    // a LinkedHashSet once wildcards are involved, else an ArrayList
    let as_set = expand && expressions.iter().any(|e| is_simple_match_pattern(e));
    let mut resources: Vec<Resolved> = Vec::new();
    for original in expressions {
        let is_exclusion = original.starts_with('-');
        let base = if is_exclusion { &original[1..] } else { original.as_str() };
        let (base, selector) = ctx.parse_expression(base)?;
        let base = resolve_date_math(&base)?;
        validate_resource_expression(is_exclusion, &base, expressions)?;
        if expand && is_simple_match_pattern(&base) {
            let matching = match_wildcard_to_resources(ctx, &base, selector)?;
            if !ctx.options.allow_no_indices && matching.is_empty() {
                return Err(not_found(&[combine_selector(&base, selector)]));
            }
            if is_exclusion {
                resources.retain(|r| !matching.contains(r));
            } else {
                for m in matching {
                    if !resources.contains(&m) {
                        resources.push(m);
                    }
                }
            }
        } else if is_exclusion {
            let target = (base.clone(), selector);
            if as_set {
                resources.retain(|r| *r != target);
            } else if let Some(pos) = resources.iter().position(|r| *r == target) {
                resources.remove(pos);
            }
        } else if ensure_alias_or_index_exists(ctx, &base, selector)? {
            let r = (base.clone(), selector);
            if !as_set || !resources.contains(&r) {
                resources.push(r);
            }
        }
    }
    Ok(resources)
}

/// validateResourceExpression + checkForRemoteIndexExpression
fn validate_resource_expression(is_exclusion: bool, current: &str, expressions: &[String]) -> Result<(), EsException> {
    if current.is_empty() {
        return Err(EsException::invalid_index_name(
            "",
            if is_exclusion { "exclusion cannot be empty" } else { "expression cannot be empty" },
        ));
    }
    if current.starts_with('_') {
        return Err(EsException::invalid_index_name(current, "must not start with '_'."));
    }
    if is_remote_index_name(current) {
        let remote: Vec<&str> = expressions.iter().map(String::as_str).filter(|e| is_remote_index_name(e)).collect();
        return Err(EsException::illegal_argument(format!(
            "Cross-cluster calls are not supported in this context but remote indices were requested: [{}]",
            remote.join(", ")
        )));
    }
    Ok(())
}

/// RemoteClusterAware.isRemoteIndexName
pub(crate) fn is_remote_index_name(expression: &str) -> bool {
    if expression.is_empty() || expression.starts_with('<') || expression.starts_with("-<") {
        return false;
    }
    match expression.find(':') {
        Some(idx) => idx > 0 && !expression[idx..].starts_with(SELECTOR_SEPARATOR),
        None => false,
    }
}

/// ensureAliasOrIndexExists
fn ensure_alias_or_index_exists(ctx: &Context, name: &str, selector: Option<Selector>) -> Result<bool, EsException> {
    let ignore_unavailable = ctx.options.ignore_unavailable;
    let Some(abstraction) = ctx.project.lookup(name) else {
        return if ignore_unavailable { Ok(false) } else { Err(not_found(&[name.to_string()])) };
    };
    // ignoreAliases (delete index, update aliases): an alias counts as
    // unavailable
    if matches!(abstraction, Abstraction::Alias(_)) && ctx.options.ignore_aliases {
        if ignore_unavailable {
            return Ok(false);
        }
        return Err(EsException::illegal_argument(format!(
            "The provided expression [{name}] matches an alias, specify the corresponding concrete indices instead."
        )));
    }
    if abstraction.is_data_stream_related() && !ctx.include_data_streams {
        if ignore_unavailable {
            return Ok(false);
        }
        return Err(not_found(&[name.to_string()]).with_meta("excluded_ds", "true"));
    }
    if ctx.options.allow_selectors && selector == Some(Selector::Failures) && !abstraction.is_data_stream_related() {
        if ignore_unavailable {
            return Ok(false);
        }
        return Err(not_found(&[combine_selector(name, selector)]));
    }
    Ok(true)
}

/// WildcardExpressionResolver.resolveAll
fn resolve_all(ctx: &Context, selector: Option<Selector>) -> Result<Vec<Resolved>, EsException> {
    let mut resolved: Vec<Resolved> = Vec::new();
    // resolveEmptyOrTrivialWildcard: the concrete indices by state and
    // visibility (getConcrete*Indices)
    let o = ctx.options;
    let data = selector.is_none_or(|s| s == Selector::Data);
    if data && (o.match_open || o.match_closed) {
        for meta in ctx.project.indices.values() {
            let state_ok = if meta.open { o.match_open } else { o.match_closed };
            if state_ok && (o.include_hidden || !meta.hidden) {
                if is_system_data_stream_index(meta) && meta.name.starts_with('.') && !ctx.project.system_access {
                    return Err(system_not_supported(&meta.name));
                }
                resolved.push((meta.name.clone(), ctx.default_selector()));
            }
        }
    }
    if !ctx.include_data_streams && o.ignore_aliases {
        return Ok(resolved);
    }
    // data streams and aliases
    for a in ctx.project.abstractions() {
        if !(o.include_hidden || !a.is_hidden()) {
            continue;
        }
        // shouldIncludeIfDataStream || shouldIncludeIfAlias
        let candidate = match a {
            Abstraction::DataStream(_) => ctx.include_data_streams,
            Abstraction::Alias(_) => !o.ignore_aliases,
            Abstraction::Index(_) => false,
        };
        if !candidate {
            continue;
        }
        if a.is_system() && matches!(a, Abstraction::DataStream(_)) && !ctx.project.system_access {
            return Err(system_not_supported(a.name()));
        }
        for r in expand_to_open_closed(ctx, a, selector)? {
            if !resolved.contains(&r) {
                resolved.push(r);
            }
        }
    }
    Ok(resolved)
}

/// WildcardExpressionResolver.matchWildcardToResources: matches in name
/// order (see the header on Elasticsearch's own order).
fn match_wildcard_to_resources(ctx: &Context, pattern: &str, selector: Option<Selector>) -> Result<Vec<Resolved>, EsException> {
    let mut matched: Vec<Resolved> = Vec::new();
    let suffix = is_suffix_match_pattern(pattern);
    let all = is_match_all_pattern(pattern);
    for a in ctx.project.abstractions() {
        let name_matches = if suffix {
            a.name().starts_with(&pattern[..pattern.len() - 1])
        } else {
            all || glob_match(pattern, a.name())
        };
        if !name_matches || !should_expand_to_index_abstraction(ctx, pattern, a)? {
            continue;
        }
        for r in expand_to_open_closed(ctx, a, selector)? {
            if !matched.contains(&r) {
                matched.push(r);
            }
        }
    }
    matched.sort();
    Ok(matched)
}

/// shouldExpandToIndexAbstraction
fn should_expand_to_index_abstraction(ctx: &Context, pattern: &str, a: Abstraction) -> Result<bool, EsException> {
    if ctx.options.ignore_aliases && matches!(a, Abstraction::Alias(_)) {
        return Ok(false);
    }
    if !ctx.include_data_streams && a.is_data_stream_related() {
        return Ok(false);
    }
    if !ctx.options.include_hidden {
        // hidden names starting with "." match a pattern starting with "."
        if a.is_hidden() && !(pattern.starts_with('.') && a.name().starts_with('.')) {
            return Ok(false);
        }
    }
    // shouldExpandToSystemIndexAbstraction: a historic system index or alias
    // expands
    if a.is_system() && matches!(a, Abstraction::DataStream(_)) && !ctx.project.system_access {
        return Err(system_not_supported(a.name()));
    }
    Ok(true)
}

/// expandToOpenClosed
fn expand_to_open_closed(ctx: &Context, a: Abstraction, selector: Option<Selector>) -> Result<Vec<Resolved>, EsException> {
    let o = ctx.options;
    // excludeState
    let excluded = |meta: &IndexMeta| match (o.match_open, o.match_closed) {
        (true, true) => false,
        (true, false) => !meta.open,
        (false, true) => meta.open,
        (false, false) => false,
    };
    let mut out = Vec::new();
    let push = |name: &str, out: &mut Vec<Resolved>| -> Result<(), EsException> {
        let meta = ctx.project.indices.get(name).ok_or_else(|| {
            EsException::internal(format!("data stream member [{name}] is not an index of the cluster state"))
        })?;
        if !excluded(meta) {
            out.push((name.to_string(), ctx.default_selector()));
        }
        Ok(())
    };
    match a {
        Abstraction::Alias(alias) if ctx.preserve_aliases => out.push((alias.name.clone(), selector)),
        Abstraction::DataStream(ds) if ctx.preserve_data_streams => out.push((ds.name.clone(), selector)),
        // a data stream alias's failure indices are its data streams'; an
        // index alias has none
        Abstraction::Alias(alias) => {
            if ctx.include_regular(selector) {
                for i in &alias.indices {
                    push(i, &mut out)?;
                }
            }
            if alias.data_stream && ctx.include_failures(selector) {
                for i in &ctx.project.alias_failure_indices(alias) {
                    push(i, &mut out)?;
                }
            }
        }
        Abstraction::Index(meta) => {
            if ctx.include_regular(selector) {
                push(&meta.name, &mut out)?;
            }
        }
        Abstraction::DataStream(ds) => {
            if ctx.include_regular(selector) {
                for i in &ds.indices {
                    push(i, &mut out)?;
                }
            }
            if ctx.include_failures(selector) {
                for i in &ds.failure_indices {
                    push(i, &mut out)?;
                }
            }
        }
    }
    Ok(out)
}

/// DateMathExpressionResolver.resolveExpression: a name between `<` and
/// `>` resolves its `{math{format|zone}}` placeholders at the current time
/// (the format uuuu.MM.dd and UTC when not given); escaped braces are
/// text.
pub(crate) fn resolve_date_math(expression: &str) -> Result<String, EsException> {
    resolve_date_math_at(expression, now_millis())
}

/// The current time in epoch milliseconds (System.currentTimeMillis).
pub(crate) fn now_millis() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// resolveExpression with the current time given (epoch milliseconds).
pub(crate) fn resolve_date_math_at(expression: &str, now: i64) -> Result<String, EsException> {
    if !(expression.starts_with('<') && expression.ends_with('>')) || expression.len() < 2 {
        return Ok(expression.to_string());
    }
    let text: Vec<char> = expression.chars().collect();
    // new String(text, from, length) with length = text.length - 1: the
    // messages quote everything after '<', the closing '>' included
    let inner: String = text[1..].iter().collect();
    let parse_error = |msg: String| EsException::new("parse_exception", msg, 400);
    let mut escape = false;
    let mut in_format = false;
    let mut in_placeholder = false;
    let mut before = String::new();
    let mut placeholder = String::new();
    for (offset, &c) in text[1..text.len() - 1].iter().enumerate() {
        let i = offset + 1;
        let escaped = escape;
        escape = false;
        if c == '\\' {
            if escaped {
                before.push(c);
            } else {
                escape = true;
            }
            continue;
        }
        if in_placeholder {
            match c {
                '{' if in_format && escaped => placeholder.push(c),
                '{' if !in_format => {
                    in_format = true;
                    placeholder.push(c);
                }
                '{' => {
                    return Err(parse_error(format!(
                        "invalid dynamic name expression [{inner}]. invalid character in placeholder at position [{i}]"
                    )))
                }
                '}' if in_format && escaped => placeholder.push(c),
                '}' if in_format => {
                    in_format = false;
                    placeholder.push(c);
                }
                '}' => {
                    before.push_str(&resolve_placeholder(&placeholder, now)?);
                    placeholder.clear();
                    in_placeholder = false;
                }
                _ => placeholder.push(c),
            }
            continue;
        }
        match c {
            '{' if escaped => before.push(c),
            '{' => in_placeholder = true,
            '}' if !escaped => {
                return Err(parse_error(format!(
                    "invalid dynamic name expression [{inner}]. invalid character at position [{i}]. `{{` and `}}` are reserved characters and should be escaped when used as part of the index name using `\\` (e.g. `\\{{text\\}}`)"
                )))
            }
            _ => before.push(c),
        }
    }
    if in_placeholder {
        return Err(parse_error(format!("invalid dynamic name expression [{inner}]. date math placeholder is open ended")));
    }
    if before.is_empty() {
        return Err(parse_error("nothing captured".into()));
    }
    Ok(before)
}

/// One placeholder's text (between its braces): the date math, then an
/// optional `{format}` or `{format|time zone}`; the instant it resolves
/// to at that zone, formatted with that format at that zone.
fn resolve_placeholder(placeholder: &str, now: i64) -> Result<String, EsException> {
    use es_data::date::{DateFormatter, DateMathError, FormatError, Now, Resolution};
    let parse_error = |msg: String| EsException::new("parse_exception", msg, 400);
    let (math, pattern, zone) = match placeholder.find('{') {
        None => (placeholder, "uuuu.MM.dd", None),
        Some(left) => {
            if placeholder.rfind('}') != Some(placeholder.len() - 1) {
                return Err(parse_error(format!(
                    "invalid dynamic name expression [{placeholder}]. missing closing `}}` for date math format"
                )));
            }
            if left + 2 == placeholder.len() {
                return Err(parse_error(format!("invalid dynamic name expression [{placeholder}]. missing date format")));
            }
            let pattern_and_zone = &placeholder[left + 1..placeholder.len() - 1];
            match pattern_and_zone.find('|') {
                Some(bar) => (&placeholder[..left], &pattern_and_zone[..bar], Some(&pattern_and_zone[bar + 1..])),
                None => (&placeholder[..left], pattern_and_zone, None),
            }
        }
    };
    // DateUtils.of: the zone ids this port resolves are offsets and the
    // fixed-offset ids
    let offset = match zone {
        None => 0,
        Some(id) => match es_data::java_time::zone_id_of(id) {
            Ok(Some(z)) => z.offset,
            _ => {
                return Err(EsException::not_supported(format!(
                    "the time zone [{id}] of a date math index name is not supported yet"
                )))
            }
        },
    };
    let formatter = DateFormatter::for_pattern(pattern).map_err(|e| match e {
        FormatError::Invalid(m, _) => EsException::illegal_argument(m),
        FormatError::Unsupported(m) => EsException::not_supported(m),
    })?;
    let millis = formatter
        .parse_date_math_now(math, Now::At(now), false, Resolution::Milliseconds, offset)
        .map_err(|e| match e {
            DateMathError::Parse(reason, _) => parse_error(reason),
            DateMathError::Convert(e) => EsException::illegal_argument(e.message()),
            DateMathError::Unsupported(m) => EsException::not_supported(m),
        })?;
    formatter.format_millis_at(millis, offset).map_err(EsException::illegal_argument)
}

/// IndexNameExpressionResolver.resolveExpressions(project, lenientExpandOpen,
/// false, true, expressions): the names the expressions resolve to, the
/// aliases that wildcards match kept as aliases (what filteringAliases
/// looks at).
pub fn resolve_expressions(project: &Project, expressions: &[String]) -> Result<BTreeSet<String>, EsException> {
    let ctx = Context { project, options: IndicesOptions::LENIENT_EXPAND_OPEN, include_data_streams: true, preserve_aliases: true, preserve_data_streams: false };
    Ok(resolve_expressions_to_resources(&ctx, expressions)?.into_iter().map(|(name, _)| name).collect())
}

/// IndexNameExpressionResolver.dataStreamNames: the data streams the
/// expressions resolve to (data streams included and kept, aliases not
/// kept), in resolution order without duplicates.
pub fn data_stream_names(project: &Project, options: IndicesOptions, expressions: &[String]) -> Result<Vec<String>, EsException> {
    let ctx = Context { project, options, include_data_streams: true, preserve_aliases: false, preserve_data_streams: true };
    let mut out: Vec<String> = Vec::new();
    for (name, _) in resolve_expressions_to_resources(&ctx, expressions)? {
        if matches!(project.lookup(&name), Some(Abstraction::DataStream(_))) && !out.contains(&name) {
            out.push(name);
        }
    }
    Ok(out)
}

/// IndexNameExpressionResolver.resolveExpressions(project, options,
/// preserveDataStreams = true, allowRemoteIndices = false, expressions),
/// as the resolve index API calls it: the names and selectors the
/// expressions resolve to, aliases and data streams that wildcards match
/// kept as they are.
pub fn resolve_abstractions(
    project: &Project,
    options: IndicesOptions,
    expressions: &[String],
) -> Result<Vec<(String, Option<Selector>)>, EsException> {
    let ctx = Context { project, options, include_data_streams: true, preserve_aliases: true, preserve_data_streams: true };
    resolve_expressions_to_resources(&ctx, expressions)
}

/// IndexNameExpressionResolver.filteringAliases: the aliases whose filters
/// apply to a search of `index` reached through `resolved`; None when the
/// index is searched unfiltered (named itself, or reached through an alias
/// without a filter).
pub fn filtering_aliases(project: &Project, index: &str, resolved: &BTreeSet<String>) -> Result<Option<Vec<String>>, EsException> {
    // isAllIndicesExpression
    if resolved.is_empty() || (resolved.len() == 1 && resolved.contains("_all")) {
        return Ok(None);
    }
    let meta = project.indices.get(index).ok_or_else(|| EsException::index_not_found(index))?;
    if resolved.contains(index) {
        return Ok(None);
    }
    if let Some(ds) = &meta.data_stream {
        // the request names the data stream itself (selectors are not
        // told apart here)
        if resolved.contains(ds) {
            return Ok(None);
        }
        // ONLY_FILTERING_DATA_STREAM_ALIASES: alias filters never apply to
        // a failure index
        let is_data = project.data_streams.get(ds).is_none_or(|d| !d.failure_indices.iter().any(|f| f == index));
        let mut required = Vec::new();
        for a in project.aliases.values().filter(|a| a.data_stream && resolved.contains(&a.name) && a.data_streams.contains(ds)) {
            if !(a.filtering_required() && is_data) {
                return Ok(None);
            }
            required.push(a.name.clone());
        }
        return Ok((!required.is_empty()).then_some(required));
    }
    if meta.aliases.is_empty() {
        return Ok(None);
    }
    // the index aliases in name order (Elasticsearch walks a hash map or
    // a hash set here; the order only orders the clauses of a filter)
    let mut aliases = Vec::new();
    for (alias, am) in &meta.aliases {
        if resolved.contains(alias) {
            if am.filter.is_none() {
                return Ok(None);
            }
            aliases.push(alias.clone());
        }
    }
    Ok(Some(aliases))
}

/// IndexNameExpressionResolver.resolveSearchRouting: the routing values of
/// each concrete index a search names, where routing narrows the shards
/// searched; None when no index is routed. An alias's search_routing
/// applies to its indices, intersected with the request's routing; an
/// index (or a non-routing alias, or a data stream that allows custom
/// routing) takes the request's routing. Two Elasticsearch quirks are
/// kept: an empty intersection drops the index from the map, so all its
/// shards are searched, and an index first reached unrouted stays
/// unrouted (`norouting`) whatever later expressions say.
pub fn resolve_search_routing(
    project: &Project,
    routing: Option<&str>,
    expressions: &[String],
) -> Result<Option<BTreeMap<String, BTreeSet<String>>>, EsException> {
    let ctx = Context { project, options: IndicesOptions::LENIENT_EXPAND_OPEN, include_data_streams: true, preserve_aliases: false, preserve_data_streams: false };
    let resolved = resolve_expressions_to_resources(&ctx, expressions)?;
    let param: Option<BTreeSet<String>> = routing.map(|r| split_string_by_comma(r).into_iter().collect());
    let mut routings: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut norouting: BTreeSet<String> = BTreeSet::new();
    // collectRoutings
    let collect = |routings: &mut BTreeMap<String, BTreeSet<String>>, norouting: &mut BTreeSet<String>, index: &str| {
        if norouting.insert(index.to_string()) {
            match &param {
                Some(p) => {
                    routings.insert(index.to_string(), p.clone());
                }
                None => {
                    routings.remove(index);
                }
            }
        }
    };
    for (resource, selector) in &resolved {
        match project.lookup(resource) {
            Some(Abstraction::Alias(alias)) => {
                // a data stream alias's failure indices are its data
                // streams'; an index alias has none
                let mut indices: Vec<String> = if ctx.include_regular(*selector) { alias.indices.clone() } else { Vec::new() };
                if alias.data_stream && ctx.include_failures(*selector) {
                    indices.extend(project.alias_failure_indices(alias));
                }
                for index in &indices {
                    if norouting.contains(index) {
                        continue;
                    }
                    let values = project
                        .indices
                        .get(index)
                        .and_then(|m| m.aliases.get(&alias.name))
                        .and_then(|am| am.search_routing.as_deref())
                        .map(split_string_by_comma)
                        .unwrap_or_default();
                    if values.is_empty() {
                        collect(&mut routings, &mut norouting, index);
                        continue;
                    }
                    let r = routings.entry(index.clone()).or_default();
                    r.extend(values);
                    if let Some(p) = &param {
                        r.retain(|v| p.contains(v));
                    }
                    if r.is_empty() {
                        routings.remove(index);
                    }
                }
            }
            Some(Abstraction::DataStream(ds)) => {
                if !ds.allow_custom_routing {
                    continue;
                }
                if ctx.include_regular(*selector) {
                    for index in &ds.indices {
                        collect(&mut routings, &mut norouting, index);
                    }
                }
                if ctx.include_failures(*selector) {
                    for index in &ds.failure_indices {
                        collect(&mut routings, &mut norouting, index);
                    }
                }
            }
            _ => collect(&mut routings, &mut norouting, resource),
        }
    }
    Ok((!routings.is_empty()).then_some(routings))
}

/// IndexNameExpressionResolver.resolveWriteIndexAbstraction for a write
/// request's index (no wildcards), then the index a write to `name` goes
/// to: IndexRequest.getConcreteWriteIndex with `create` the source of a
/// create request (which resolves data streams too), else
/// IndexAbstraction.getWriteIndex() (with data streams resolved when
/// `include_data_streams`).
pub fn resolve_write_index(project: &Project, name: &str, include_data_streams: bool) -> Result<String, EsException> {
    resolve_concrete_write_index(project, name, include_data_streams, None)
}

/// resolve_write_index for a create request whose source is `source`: a
/// time_series data stream picks its backing index by the document's
/// timestamp.
pub fn resolve_create_write_index(project: &Project, name: &str, source: &[u8]) -> Result<String, EsException> {
    resolve_concrete_write_index(project, name, true, Some(source))
}

fn resolve_concrete_write_index(project: &Project, name: &str, include_data_streams: bool, create: Option<&[u8]>) -> Result<String, EsException> {
    let ctx = Context {
        project,
        options: IndicesOptions::STRICT_SINGLE_INDEX_NO_EXPAND_FORBID_CLOSED,
        include_data_streams,
        preserve_aliases: false,
        preserve_data_streams: false,
    };
    let resources = resolve_expressions_to_resources(&ctx, &[name.to_string()])?;
    let [(resource, _)] = resources.as_slice() else {
        return Err(EsException::illegal_argument(
            "unable to return a single target as the provided expression and options got resolved to multiple targets",
        ));
    };
    let write_index = match project.lookup(resource).expect("resolved resources exist") {
        Abstraction::Index(meta) => meta.name.clone(),
        // IndexAbstraction.Alias.getWriteIndex(request, project): the write
        // index of the write data stream, as it picks it
        Abstraction::Alias(a) if a.data_stream => {
            let write = a.write_index.clone().ok_or_else(|| no_write_index(&a.name))?;
            match (create, project.indices.get(&write).and_then(|m| m.data_stream.as_ref()).and_then(|d| project.data_streams.get(d))) {
                (Some(source), Some(ds)) => data_stream_write_index_for_create(project, ds, source)?,
                _ => write,
            }
        }
        Abstraction::Alias(a) => a.write_index.clone().ok_or_else(|| no_write_index(&a.name))?,
        Abstraction::DataStream(ds) => match create {
            Some(source) => data_stream_write_index_for_create(project, ds, source)?,
            None => data_stream_write_index(ds)?,
        },
    };
    // SystemResourceAccess.checkSystemIndexAccess
    if !project.system_access && project.indices.get(&write_index).is_some_and(is_system_data_stream_index) {
        return Err(system_not_supported(&write_index));
    }
    Ok(write_index)
}

/// DataStream.getWriteIndex(): the newest backing index.
fn data_stream_write_index(ds: &DataStreamInfo) -> Result<String, EsException> {
    ds.indices.last().cloned().ok_or_else(|| EsException::internal(format!("data stream [{}] has no backing index", ds.name)))
}

/// DataStream.getWriteIndex(IndexRequest, project) for a create request
/// (IndexRequest.getConcreteWriteIndex), after TransportBulkAction's lazy
/// rollover: a time_series data stream picks the backing index whose range
/// holds the document's timestamp (selectTimeSeriesWriteIndex), else fails
/// with a TimestampError. The timestamp is read from the source: an ingest
/// pipeline's raw timestamp (IndexRequest.getRawTimestamp) is not kept.
/// (A data stream marked rollover_on_write has rolled over before:
/// documents.rs lazy_rollovers.)
fn data_stream_write_index_for_create(project: &Project, ds: &DataStreamInfo, source: &[u8]) -> Result<String, EsException> {
    if !ds.index_mode.as_deref().is_some_and(|m| m == "time_series") {
        return data_stream_write_index(ds);
    }
    let timestamp = crate::ts_routing::time_series_timestamp(source)?;
    if let Some(index) = select_time_series_write_index(project, ds, timestamp) {
        return Ok(index);
    }
    let setting = |index: &str, key: &str| {
        project
            .indices
            .get(index)
            .and_then(|m| m.settings.get(key))
            .map(es_index::templates::setting_value_text)
            .unwrap_or_else(|| "null".to_string())
    };
    let ranges: String = ds
        .indices
        .iter()
        .map(|i| {
            format!(
                "[{},{}]",
                setting(i, es_index::time_series::INDEX_TIME_SERIES_START_TIME),
                setting(i, es_index::time_series::INDEX_TIME_SERIES_END_TIME)
            )
        })
        .collect();
    Err(crate::ts_routing::timestamp_error(format!(
        "the document timestamp [{}] is outside of ranges of currently writable indices [{ranges}]",
        es_index::time_series_provider::format_bound(timestamp)
    )))
}

/// DataStream.selectTimeSeriesWriteIndex: the newest time_series backing
/// index with start <= timestamp < end.
pub fn select_time_series_write_index(project: &Project, ds: &DataStreamInfo, timestamp: i64) -> Option<String> {
    ds.indices.iter().rev().find_map(|index| {
        let meta = project.indices.get(index)?;
        let text = |key: &str| meta.settings.get(key).map(es_index::templates::setting_value_text);
        if !text(es_index::settings::INDEX_MODE).is_some_and(|m| m.eq_ignore_ascii_case("time_series")) {
            return None;
        }
        let bound = |key: &str| es_index::time_series::date_setting(key, &|k| text(k)).ok();
        let start = bound(es_index::time_series::INDEX_TIME_SERIES_START_TIME)?;
        let end = bound(es_index::time_series::INDEX_TIME_SERIES_END_TIME)?;
        (start <= timestamp && timestamp < end).then(|| index.clone())
    })
}

/// IndexNameExpressionResolver.concreteWriteIndex(project, options, index,
/// allowNoIndices, includeDataStreams) with the request's allow_no_indices:
/// the write index of each resource the expression resolves to (an index
/// is its own), which must come to one index (none only when allowed).
pub fn concrete_write_index(
    project: &Project,
    options: IndicesOptions,
    expression: &str,
    include_data_streams: bool,
) -> Result<Option<String>, EsException> {
    let ctx = Context { project, options, include_data_streams, preserve_aliases: false, preserve_data_streams: false };
    let resources = resolve_expressions_to_resources(&ctx, &[expression.to_string()])?;
    let mut result: Vec<String> = Vec::new();
    for (resource, _) in &resources {
        let write_index = match project.lookup(resource).expect("resolved resources exist") {
            Abstraction::Index(meta) => meta.name.clone(),
            Abstraction::Alias(a) => a.write_index.clone().ok_or_else(|| no_write_index(&a.name))?,
            // DataStream.getWriteIndex(): the newest backing index
            Abstraction::DataStream(ds) => data_stream_write_index(ds)?,
        };
        if !result.contains(&write_index) {
            result.push(write_index);
        }
    }
    if options.allow_no_indices && result.is_empty() {
        return Ok(None);
    }
    if result.len() != 1 {
        return Err(EsException::illegal_argument(format!(
            "The index expression [{expression}] and options provided did not point to a single write-index"
        )));
    }
    Ok(result.pop())
}

/// ProjectMetadata.resolveWriteIndexRouting
pub fn resolve_write_index_routing(project: &Project, routing: Option<String>, alias_or_index: &str) -> Result<Option<String>, EsException> {
    let Some(alias) = project.aliases.get(alias_or_index) else {
        return Ok(routing);
    };
    let write_index = alias
        .write_index
        .as_ref()
        .ok_or_else(|| EsException::illegal_argument(format!("alias [{alias_or_index}] does not have a write index")))?;
    match project.indices.get(write_index).and_then(|m| m.aliases.get(&alias.name)) {
        Some(am) => resolve_routing(routing, alias_or_index, am),
        None => Ok(routing),
    }
}

/// ProjectMetadata.resolveIndexRouting (get by id)
pub fn resolve_index_routing(project: &Project, routing: Option<String>, alias_or_index: &str) -> Result<Option<String>, EsException> {
    let Some(alias) = project.aliases.get(alias_or_index) else {
        return Ok(routing);
    };
    if alias.indices.len() > 1 {
        // rejectSingleIndexOperation: Arrays.toString inside brackets
        return Err(EsException::illegal_argument(format!(
            "Alias [{alias_or_index}] has more than one index associated with it [[{}]], can't execute a single index op",
            alias.indices.join(", ")
        )));
    }
    // AliasMetadata.getFirstAliasMetadata: a backing index holds no
    // metadata of a data stream alias, which Elasticsearch then reads
    // (the requests that get here exclude data streams before)
    let Some(am) = project.indices.get(&alias.indices[0]).and_then(|m| m.aliases.get(&alias.name)) else {
        return Err(EsException::not_supported(format!(
            "index routing through data stream alias [{alias_or_index}] is not supported yet"
        )));
    };
    resolve_routing(routing, alias_or_index, am)
}

/// ProjectMetadata.resolveRouting: the alias index routing overrides the
/// request's, which must equal it when given.
fn resolve_routing(routing: Option<String>, alias_or_index: &str, am: &AliasMetadata) -> Result<Option<String>, EsException> {
    let Some(index_routing) = &am.index_routing else {
        return Ok(routing);
    };
    if index_routing.contains(',') {
        return Err(EsException::illegal_argument(format!(
            "index/alias [{alias_or_index}] provided with routing value [{index_routing}] that resolved to several routing values, rejecting operation"
        )));
    }
    if let Some(r) = &routing {
        if r != index_routing {
            return Err(EsException::illegal_argument(format!(
                "Alias [{alias_or_index}] has index routing associated with it [{index_routing}], and was provided with routing value [{r}], rejecting operation"
            )));
        }
    }
    Ok(Some(index_routing.clone()))
}

/// ProjectMetadata.findDataStreams: index -> its data stream.
pub fn data_stream_of<'p>(project: &'p Project, index: &str) -> Option<&'p str> {
    project.indices.get(index).and_then(|m| m.data_stream.as_deref())
}

#[cfg(test)]
mod tests {

    /// DateMathExpressionResolverTests: placeholders, formats, time zones,
    /// escapes and the parse errors
    #[test]
    fn date_math_index_names_resolve_their_placeholders() {
        // 2026-12-23T23:30:00Z
        let now = 1_798_068_600_000;
        let r = |e: &str| resolve_date_math_at(e, now);
        assert_eq!(r("index-name").unwrap(), "index-name");
        assert_eq!(r("<.marvel-{now}>").unwrap(), ".marvel-2026.12.23");
        assert_eq!(r("<wild*card-{now}*>").unwrap(), "wild*card-2026.12.23*");
        assert_eq!(r("<.marvel-test>").unwrap(), ".marvel-test");
        assert_eq!(r("<.text1-{now/d}-text2-{now/M}>").unwrap(), ".text1-2026.12.23-text2-2026.12.01");
        assert_eq!(r("<.marvel-{now/d{yyyy.MM.dd}}>").unwrap(), ".marvel-2026.12.23");
        assert_eq!(r("<.mar\\{v\\}el-{now/d}>").unwrap(), ".mar{v}el-2026.12.23");
        assert_eq!(r("<.marvel-{now/d{'\\{year\\}'yyyy}}>").unwrap(), ".marvel-{year}2026");
        assert_eq!(r("<zz-{now-1d/d}>").unwrap(), "zz-2026.12.22");
        // rounded at the zone, printed at the zone
        assert_eq!(r("<.marvel-{now/d{yyyy.MM.dd|+01:00}}>").unwrap(), ".marvel-2026.12.24");
        assert_eq!(r("<.marvel-{now/d{yyyy.MM.dd|-12:00}}>").unwrap(), ".marvel-2026.12.23");
        assert_eq!(r("<.marvel-{now{yyyy.MM.dd'T'HH|UTC+02:30}}>").unwrap(), ".marvel-2026.12.24T02");
        let message = |e: &str| {
            let e = r(e).unwrap_err();
            assert_eq!(e.error_type, "parse_exception");
            e.reason
        };
        assert_eq!(
            message("<.mar}vel-{now/d}>"),
            "invalid dynamic name expression [.mar}vel-{now/d}>]. invalid character at position [5]. `{` and `}` are reserved characters and should be escaped when used as part of the index name using `\\` (e.g. `\\{text\\}`)"
        );
        assert_eq!(message("<.marvel-{now/d{}>"), "invalid dynamic name expression [.marvel-{now/d{}>]. date math placeholder is open ended");
        assert_eq!(message("<.marvel-{now/d{}}>"), "invalid dynamic name expression [now/d{}]. missing date format");
        assert_eq!(message("<.marvel-{now/d>"), "invalid dynamic name expression [.marvel-{now/d>]. date math placeholder is open ended");
        assert_eq!(
            message("<.marvel-{now/d{yyyy}x}>"),
            "invalid dynamic name expression [now/d{yyyy}x]. missing closing `}` for date math format"
        );
        assert_eq!(
            message("<.marvel-{now/d{yy{yy}}>"),
            "invalid dynamic name expression [.marvel-{now/d{yy{yy}}>]. invalid character in placeholder at position [18]"
        );
        assert_eq!(r("<{now}>").unwrap(), "2026.12.23");
        assert_eq!(message("<>"), "nothing captured");
    }

    use super::*;

    fn meta(name: &str, hidden: bool) -> IndexMeta {
        IndexMeta {
            name: name.into(),
            uuid: "u".into(),
            open: true,
            hidden,
            system: false,
            frozen: false,
            settings: Settings::new(),
            mapping: None,
            aliases: BTreeMap::new(),
            data_stream: None,
            closing_block: None,
        }
    }

    fn project() -> Project {
        let mut p = Project::default();
        for (n, h) in [("w1", false), ("w2", false), ("logs1", false), (".ds-ilm-1", true), ("h1", true)] {
            p.indices.insert(n.into(), meta(n, h));
        }
        p.indices.get_mut(".ds-ilm-1").unwrap().data_stream = Some("ilm".into());
        p.data_streams.insert(
            "ilm".into(),
            DataStreamInfo { name: "ilm".into(), hidden: true, system: false, indices: vec![".ds-ilm-1".into()], failure_indices: vec![], allow_custom_routing: false, index_mode: None, rollover_on_write: false, failure_rollover_on_write: false, failure_store_option: None, generation: 1, replicated: false, settings: Default::default(), mappings: None },
        );
        p
    }

    fn resolve(exprs: &[&str], options: IndicesOptions) -> Result<Vec<String>, EsException> {
        let exprs: Vec<String> = exprs.iter().map(|s| s.to_string()).collect();
        concrete_index_names(&project(), options, true, &exprs)
    }

    const STRICT: IndicesOptions = IndicesOptions::STRICT_EXPAND_OPEN;

    #[test]
    fn expressions_resolve_like_elasticsearch() {
        assert_eq!(resolve(&["w*", "-w2"], STRICT).unwrap(), ["w1"]);
        assert_eq!(resolve(&["-w1"], STRICT).unwrap(), Vec::<String>::new());
        assert_eq!(resolve(&["w2", "w1", "w2"], STRICT).unwrap(), ["w2", "w1"]);
        assert_eq!(resolve(&["*"], STRICT).unwrap(), ["logs1", "w1", "w2"]);
        assert_eq!(resolve(&[".ds-*"], STRICT).unwrap(), [".ds-ilm-1"]);
        assert_eq!(resolve(&["il*"], STRICT).unwrap(), Vec::<String>::new());
        assert_eq!(resolve(&["ilm"], STRICT).unwrap(), [".ds-ilm-1"]);
        assert_eq!(resolve(&["w1::data"], STRICT).unwrap(), ["w1"]);
        assert_eq!(resolve(&["<w1>"], STRICT).unwrap(), ["w1"]);
        assert_eq!(resolve(&["*", "-*"], STRICT).unwrap(), Vec::<String>::new());
        let all = IndicesOptions { include_hidden: true, ..STRICT };
        // Elasticsearch's order here is a HashSet's; this port's is by name
        assert_eq!(resolve(&["_all"], all).unwrap(), [".ds-ilm-1", "h1", "logs1", "w1", "w2"]);
    }

    #[test]
    fn delete_index_options_skip_aliases_and_data_streams() {
        // DeleteIndexRequest.DEFAULT_INDICES_OPTIONS, includeDataStreams false
        let delete = IndicesOptions {
            match_closed: true,
            allow_alias_to_multiple_indices: false,
            allow_selectors: false,
            ignore_aliases: true,
            ..STRICT
        };
        let mut p = project();
        p.indices.get_mut("w1").unwrap().aliases.insert("al".into(), AliasMetadata::default());
        p.build_aliases(&[]);
        let run = |exprs: &[&str], o: IndicesOptions| {
            let exprs: Vec<String> = exprs.iter().map(|s| s.to_string()).collect();
            concrete_index_names(&p, o, false, &exprs)
        };
        // a backing index is a concrete index, not data-stream related
        assert_eq!(run(&[".ds-*"], delete).unwrap(), [".ds-ilm-1"]);
        assert_eq!(run(&[".ds-ilm-1"], delete).unwrap(), [".ds-ilm-1"]);
        let e = run(&["ilm"], delete).unwrap_err();
        assert_eq!(e.reason, "no such index [ilm]");
        assert!(e.metadata.iter().any(|(k, v)| k == "excluded_ds" && v == &["true".to_string()]));
        assert_eq!(run(&["*"], delete).unwrap(), ["logs1", "w1", "w2"]);
        let all = IndicesOptions { include_hidden: true, ..delete };
        assert_eq!(run(&["*", "-.ds-*"], all).unwrap(), ["h1", "logs1", "w1", "w2"]);
        assert_eq!(run(&["a*"], delete).unwrap(), Vec::<String>::new());
        assert_eq!(
            run(&["al"], delete).unwrap_err().reason,
            "The provided expression [al] matches an alias, specify the corresponding concrete indices instead."
        );
        assert_eq!(run(&["al", "w1"], IndicesOptions { ignore_unavailable: true, ..delete }).unwrap(), ["w1"]);
    }

    #[test]
    fn resolution_errors_match_elasticsearch() {
        assert_eq!(resolve(&["nope"], STRICT).unwrap_err().reason, "no such index [nope]");
        assert_eq!(resolve(&["_nope"], STRICT).unwrap_err().reason, "Invalid index name [_nope], must not start with '_'.");
        assert_eq!(resolve(&["w1", ""], STRICT).unwrap_err().reason, "Invalid index name [], expression cannot be empty");
        assert_eq!(resolve(&["w1", "-"], STRICT).unwrap_err().reason, "Invalid index name [], exclusion cannot be empty");
        assert_eq!(
            resolve(&["a:b", "c"], STRICT).unwrap_err().reason,
            "Cross-cluster calls are not supported in this context but remote indices were requested: [a:b]"
        );
        assert_eq!(resolve(&["w1::failures"], STRICT).unwrap_err().reason, "no such index [w1::failures]");
        assert_eq!(
            resolve(&["w1::x"], STRICT).unwrap_err().reason,
            "Invalid index name [w1::x], invalid usage of :: separator, [x] is not a recognized selector"
        );
        let strict_empty = IndicesOptions { allow_no_indices: false, ..STRICT };
        assert_eq!(resolve(&["nope*"], strict_empty).unwrap_err().reason, "no such index [nope*]");
        let lenient = IndicesOptions { ignore_unavailable: true, allow_no_indices: false, ..STRICT };
        let e = resolve(&["n1", "n2"], lenient).unwrap_err();
        assert_eq!(e.reason, "no such index [null]");
        assert_eq!(e.metadata[1], ("resource.id".to_string(), vec!["n1".to_string(), "n2".to_string()]));
        let none = IndicesOptions { match_open: false, allow_no_indices: false, ..STRICT };
        assert_eq!(resolve(&["_all"], none).unwrap_err().reason, "no such index [_all] and no indices exist");
    }

    fn alias_project() -> Project {
        let mut p = project();
        let am = |write: Option<bool>, filter: Option<&str>, routing: Option<&str>| AliasMetadata {
            filter: filter.map(|f| f.as_bytes().to_vec()),
            index_routing: routing.map(str::to_string),
            search_routing: routing.map(str::to_string),
            write_index: write,
            is_hidden: None,
        };
        let w1 = &mut p.indices.get_mut("w1").unwrap().aliases;
        w1.insert("both".into(), am(None, None, None));
        w1.insert("filtered".into(), am(None, Some(r#"{"term":{"k":"a"}}"#), None));
        w1.insert("only1".into(), am(None, None, Some("r1")));
        let w2 = &mut p.indices.get_mut("w2").unwrap().aliases;
        w2.insert("both".into(), am(Some(true), None, None));
        w2.insert("filtered".into(), am(None, Some(r#"{"term":{"k":"b"}}"#), None));
        w2.insert("nowrite".into(), am(Some(false), None, None));
        p.build_aliases(&[]);
        p
    }

    #[test]
    fn aliases_resolve_like_elasticsearch() {
        let p = alias_project();
        let run = |exprs: &[&str], o: IndicesOptions| {
            let exprs: Vec<String> = exprs.iter().map(|s| s.to_string()).collect();
            concrete_index_names(&p, o, true, &exprs)
        };
        assert_eq!(run(&["both"], STRICT).unwrap(), ["w1", "w2"]);
        assert_eq!(run(&["bo*"], STRICT).unwrap(), ["w1", "w2"]);
        assert_eq!(run(&["only1", "w2"], STRICT).unwrap(), ["w1", "w2"]);
        let single = IndicesOptions::STRICT_SINGLE_INDEX_NO_EXPAND_FORBID_CLOSED;
        assert_eq!(
            run(&["both"], single).unwrap_err().reason,
            "alias [both] has more than one index associated with it [w1, w2], can't execute a single index op"
        );
        assert_eq!(p.aliases["both"].write_index.as_deref(), Some("w2"));
        assert_eq!(p.aliases["only1"].write_index.as_deref(), Some("w1"));
        assert_eq!(p.aliases["nowrite"].write_index, None);
        assert_eq!(resolve_write_index(&p, "both", false).unwrap(), "w2");
        assert!(resolve_write_index(&p, "nowrite", false).unwrap_err().reason.starts_with("no write index is defined for alias [nowrite]."));
        assert!(resolve_write_index(&p, "filtered", false).unwrap_err().reason.starts_with("no write index is defined for alias [filtered]."));
        // alias index routing overrides, and must agree with, the request's
        assert_eq!(resolve_write_index_routing(&p, None, "only1").unwrap().as_deref(), Some("r1"));
        assert_eq!(
            resolve_write_index_routing(&p, Some("x".into()), "only1").unwrap_err().reason,
            "Alias [only1] has index routing associated with it [r1], and was provided with routing value [x], rejecting operation"
        );
        assert_eq!(
            resolve_index_routing(&p, None, "both").unwrap_err().reason,
            "Alias [both] has more than one index associated with it [[w1, w2]], can't execute a single index op"
        );
    }

    #[test]
    fn search_routing_like_elasticsearch() {
        let mut p = alias_project();
        let am = AliasMetadata { search_routing: Some("a,b".into()), ..Default::default() };
        p.indices.get_mut("w2").unwrap().aliases.insert("sr".into(), am);
        p.build_aliases(&[]);
        let run = |routing: Option<&str>, exprs: &[&str]| {
            resolve_search_routing(&p, routing, &exprs.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap()
        };
        let one = |index: &str, values: &[&str]| {
            Some(BTreeMap::from([(index.to_string(), values.iter().map(|v| v.to_string()).collect::<BTreeSet<_>>())]))
        };
        assert_eq!(run(None, &["w1", "w2"]), None);
        // the request's routing applies to every index it names
        assert_eq!(run(Some("x,y"), &["w1"]), one("w1", &["x", "y"]));
        // an alias's search routing, intersected with the request's
        assert_eq!(run(None, &["only1"]), one("w1", &["r1"]));
        assert_eq!(run(Some("b,c"), &["sr"]), one("w2", &["b"]));
        // an empty intersection drops the index: all its shards are searched
        assert_eq!(run(Some("c"), &["sr"]), None);
        // an index reached unrouted stays unrouted, before or after the alias
        assert_eq!(run(None, &["w1", "only1"]), None);
        assert_eq!(run(None, &["only1", "w1"]), None);
        // a wildcard expands the alias to its indices: its routing is lost
        assert_eq!(run(None, &["only*"]), None);
        // an empty routing parameter routes to no value at all
        assert_eq!(run(Some(""), &["w1"]), one("w1", &[]));
    }

    #[test]
    fn filtering_aliases_like_elasticsearch() {
        let p = alias_project();
        let names = |exprs: &[&str]| resolve_expressions(&p, &exprs.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap();
        // wildcards keep the aliases they match
        assert!(names(&["filt*"]).contains("filtered"));
        assert_eq!(filtering_aliases(&p, "w1", &names(&["filtered"])).unwrap(), Some(vec!["filtered".to_string()]));
        // the index named itself, or through an alias without a filter
        assert_eq!(filtering_aliases(&p, "w1", &names(&["filtered", "w1"])).unwrap(), None);
        assert_eq!(filtering_aliases(&p, "w1", &names(&["filtered", "both"])).unwrap(), None);
        assert_eq!(filtering_aliases(&p, "w2", &names(&["filtered"])).unwrap(), Some(vec!["filtered".to_string()]));
    }
}
