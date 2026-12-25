// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   cluster/metadata/AliasAction.java (Add, Remove, RemoveIndex,
//     AddDataStreamAlias, RemoveDataStreamAlias: apply)
//   cluster/metadata/DataStreamMetadata.java (withAlias, withRemovedAlias)
//   cluster/metadata/MetadataIndexAliasesService.java (applyAliasActions,
//     validateAliasTargetIsNotDSBackingIndex)
//   cluster/metadata/AliasValidator.java (validateAlias, validateAliasStandalone)
//   cluster/metadata/MetadataCreateIndexService.java (validateIndexOrAliasName)
//   cluster/metadata/ProjectMetadata.java (Builder.validateAlias,
//     Builder.ensureNoNameCollisions, collectAliasDuplicates, withAddedIndex)
//   cluster/metadata/IndexNameExpressionResolver.java (SYSTEM_INDEX_ENFORCEMENT_INDEX_VERSION)
//   index/Index.java (hashCode)
//   indices/InvalidAliasNameException.java
//   rest/action/admin/indices/AliasesNotFoundException.java
//   tasks/TaskResultsService.java, synonyms/SynonymsManagementAPIService.java
//     (the system index descriptors of the server)
//
// The alias side of a cluster state update, over the index metadata the
// master holds. Where Elasticsearch walks a HashSet or an HPPC map (the
// indices of an alias, the aliases of the project), the order differs from
// one JVM to the next; this port walks names in order.
//
// IndexMode.validateAlias (routing on time series indices) has nothing to
// check here: this node creates no time series index.

use std::collections::{BTreeMap, BTreeSet};

use core_codec_lucene::java_hash::{hash_code_order, string_hash_code};
use es_codec::index_metadata::{AliasMetadata, IndexMetadata};

use crate::errors::EsException;
use crate::data_streams::{alias_with, alias_without, AliasRemoval};
use crate::gateway::{DataStreamAliasInfo, DataStreams};
use crate::indices::{INVALID_FILENAME_CHARS, MAX_INDEX_NAME_BYTES as MAX_NAME_BYTES};

/// AliasAction, after the transport action resolved indices and names.
#[derive(Debug, Clone, PartialEq)]
pub enum AliasAction {
    Add { index: String, alias: String, metadata: AliasMetadata },
    Remove { index: String, alias: String, must_exist: Option<bool> },
    RemoveIndex { index: String },
    /// a data stream alias for one data stream (`filter`: its JSON)
    AddDataStreamAlias { alias: String, data_stream: String, write_data_stream: Option<bool>, filter: Option<String> },
    RemoveDataStreamAlias { alias: String, data_stream: String, must_exist: Option<bool> },
}

impl AliasAction {
    /// AliasAction.getIndex: the index, or the data stream of a data
    /// stream alias action
    pub fn index(&self) -> &str {
        match self {
            AliasAction::Add { index, .. } | AliasAction::Remove { index, .. } | AliasAction::RemoveIndex { index } => index,
            AliasAction::AddDataStreamAlias { data_stream, .. } | AliasAction::RemoveDataStreamAlias { data_stream, .. } => data_stream,
        }
    }
}

/// InvalidAliasNameException(name, description)
pub fn invalid_alias_name(name: &str, description: &str) -> EsException {
    EsException::new("invalid_alias_name_exception", format!("Invalid alias name [{name}]: {description}"), 400)
}

/// AliasesNotFoundException: "aliases [a, b] missing" with the names as
/// its resources.
pub fn aliases_not_found(names: &[String]) -> EsException {
    EsException::new("aliases_not_found_exception", format!("aliases [{}] missing", names.join(", ")), 404)
        .with_meta("resource.type", "aliases")
        .with_meta_list("resource.id", names)
}

/// IllegalStateException, which ExceptionsHelper reports as 500
fn illegal_state(reason: String) -> EsException {
    EsException { status: 500, ..EsException::java("illegal_state_exception", reason) }
}


/// MetadataCreateIndexService.validateIndexOrAliasName with
/// InvalidAliasNameException.
pub fn validate_alias_name(name: &str) -> Result<(), EsException> {
    validate_index_or_alias_name(name).map_err(|desc| invalid_alias_name(name, &desc))
}

/// MetadataCreateIndexService.validateIndexOrAliasName: the description
/// of the first rule the name breaks, for the caller's exception.
pub fn validate_index_or_alias_name(name: &str) -> Result<(), String> {
    let fail = |desc: String| Err(desc);
    if name.is_empty() {
        return fail("must not be empty".into());
    }
    if name.chars().any(|c| matches!(c, '\\' | '/' | '*' | '?' | '"' | '<' | '>' | '|' | ' ' | ',')) {
        return fail(format!("must not contain the following characters {INVALID_FILENAME_CHARS}"));
    }
    if name.contains('#') {
        return fail("must not contain '#'".into());
    }
    if name.contains(':') {
        return fail("must not contain ':'".into());
    }
    if name.starts_with(['_', '-', '+']) {
        return fail("must not start with '_', '-', or '+'".into());
    }
    if name.len() > MAX_NAME_BYTES {
        return fail(format!("index name is too long, ({} > {MAX_NAME_BYTES})", name.len()));
    }
    if name == "." || name == ".." {
        return fail("must not be '.' or '..'".into());
    }
    Ok(())
}

/// Strings.hasText: a character that is not Java whitespace
fn has_text(s: &str) -> bool {
    s.chars().any(|c| !c.is_whitespace())
}

/// AliasValidator.validateAliasStandalone
pub fn validate_alias_standalone(alias: &str, index_routing: Option<&str>) -> Result<(), EsException> {
    if !has_text(alias) {
        return Err(EsException::illegal_argument("alias name is required"));
    }
    validate_alias_name(alias)?;
    if index_routing.is_some_and(|r| r.contains(',')) {
        return Err(EsException::illegal_argument(format!("alias [{alias}] has several index routing values associated with it")));
    }
    Ok(())
}

/// AliasValidator.validateAlias: `taken` says whether an index or data
/// stream of that name exists.
pub fn validate_alias(alias: &str, index: &str, index_routing: Option<&str>, taken: impl Fn(&str) -> bool) -> Result<(), EsException> {
    validate_alias_standalone(alias, index_routing)?;
    if !has_text(index) {
        return Err(EsException::illegal_argument("index name is required"));
    }
    if taken(alias) {
        return Err(invalid_alias_name(alias, "an index, data stream, ESQL view, or ESQL dataset exists with the same name as the alias"));
    }
    Ok(())
}

/// SystemIndices.isSystemName for the server's own descriptors
/// (TaskResultsService: `.tasks*`; SynonymsManagementAPIService:
/// `.synonyms-*` and its alias `.synonyms`). Aliases with such names are
/// made hidden by Elasticsearch; this node gives them only to the system
/// indices its descriptors create, and refuses them elsewhere.
pub fn check_not_system_name(alias: &str) -> Result<(), EsException> {
    if alias.starts_with(".tasks") || alias == ".synonyms" || alias.starts_with(".synonyms-") {
        return Err(EsException::not_supported(format!("[{alias}] is a system index name; system aliases are not supported yet")));
    }
    Ok(())
}

/// The aliases one index holds, as the project-wide checks see them.
#[derive(Debug, Clone)]
pub struct AliasHolder<'a> {
    pub index: &'a str,
    pub uuid: &'a str,
    pub system: bool,
    /// index.version.created
    pub created: i32,
    pub aliases: &'a BTreeMap<String, AliasMetadata>,
}

impl<'a> AliasHolder<'a> {
    pub fn of(meta: &'a IndexMetadata) -> AliasHolder<'a> {
        AliasHolder {
            index: &meta.name,
            uuid: meta.uuid(),
            system: meta.system,
            created: meta.setting("index.version.created").and_then(|v| v.parse().ok()).unwrap_or(0),
            aliases: &meta.aliases,
        }
    }
}

/// Index.hashCode: the name's hash mixed with the UUID's.
fn index_hash_code(name: &str, uuid: &str) -> i32 {
    string_hash_code(name).wrapping_mul(31).wrapping_add(string_hash_code(uuid))
}

/// IndexVersions.V_8_0_0 (SYSTEM_INDEX_ENFORCEMENT_INDEX_VERSION)
const SYSTEM_INDEX_ENFORCEMENT_INDEX_VERSION: i32 = 8_00_00_99;

/// ProjectMetadata.Builder.validateAlias for every alias, then
/// ensureNoNameCollisions, over every index of the project.
pub fn validate_project(holders: &[AliasHolder], streams: &DataStreams) -> Result<(), EsException> {
    let mut by_alias: BTreeMap<&str, Vec<&AliasHolder>> = BTreeMap::new();
    for h in holders {
        for alias in h.aliases.keys() {
            by_alias.entry(alias).or_default().push(h);
        }
    }
    for (alias, indices) in &mut by_alias {
        // the builder collects each alias's indices in a HashSet<Index>:
        // the error lists come out in its iteration order. Insertion order
        // (the index map's) only decides between indices sharing a bucket
        let hashes: Vec<i32> = indices.iter().map(|h| index_hash_code(h.index, h.uuid)).collect();
        let order = hash_code_order(&hashes);
        *indices = order.into_iter().map(|i| indices[i]).collect();
        validate_one_alias(alias, indices)?;
    }
    // ensureNoNameCollisions
    let index_names: BTreeMap<&str, &AliasHolder> = holders.iter().map(|h| (h.index, h)).collect();
    let stream_names: Vec<&str> = streams.streams.iter().map(|s| s.name.as_str()).collect();
    let mut duplicates: Vec<String> = Vec::new();
    let mut with_indices: Vec<&str> = Vec::new();
    let mut with_streams: Vec<&str> = Vec::new();
    for ds_alias in streams.aliases.iter().map(|a| &a.name) {
        if by_alias.contains_key(ds_alias.as_str()) {
            duplicates.push(format!("data stream alias and indices alias have the same name ({ds_alias})"));
        }
        if index_names.contains_key(ds_alias.as_str()) {
            with_indices.push(ds_alias);
        }
        if stream_names.contains(&ds_alias.as_str()) {
            with_streams.push(ds_alias);
        }
    }
    for alias in by_alias.keys() {
        if stream_names.contains(alias) {
            with_streams.push(alias);
        }
        if index_names.contains_key(alias) {
            with_indices.push(alias);
        }
    }
    for ds in &stream_names {
        if index_names.contains_key(ds) {
            duplicates.push(format!("data stream [{ds}] conflicts with index"));
        }
    }
    // collectAliasDuplicates (indices)
    for h in holders {
        for alias in &with_indices {
            if h.aliases.contains_key(*alias) {
                duplicates.push(format!("{alias} (alias of [{}/{}]) conflicts with index", h.index, h.uuid));
            }
        }
    }
    // collectAliasDuplicates (data streams)
    for alias in &with_streams {
        let mut reported = false;
        for h in holders {
            if h.aliases.contains_key(*alias) {
                duplicates.push(format!("{alias} (alias of [{}/{}]) conflicts with data stream", h.index, h.uuid));
                reported = true;
            }
        }
        if !reported && stream_names.contains(alias) {
            duplicates.push(format!("data stream alias and data stream have the same name ({alias})"));
        }
    }
    if !duplicates.is_empty() {
        return Err(illegal_state(format!(
            "index, alias, data stream, view, and dataset names need to be unique, but the following duplicates were found [{}]",
            duplicates.join(", ")
        )));
    }
    Ok(())
}

/// ProjectMetadata.Builder.validateAlias
fn validate_one_alias(alias: &str, indices: &[&AliasHolder]) -> Result<(), EsException> {
    let writes: Vec<&str> = indices.iter().filter(|h| h.aliases[alias].write_index == Some(true)).map(|h| h.index).collect();
    if writes.len() > 1 {
        return Err(illegal_state(format!("alias [{alias}] has more than one write index [{}]", writes.join(","))));
    }
    let (hidden, visible): (Vec<&&AliasHolder>, Vec<&&AliasHolder>) =
        indices.iter().partition(|h| h.aliases[alias].is_hidden == Some(true));
    if !hidden.is_empty() && !visible.is_empty() {
        let names = |l: &[&&AliasHolder]| l.iter().map(|h| h.index).collect::<Vec<_>>().join(",");
        return Err(illegal_state(format!(
            "alias [{alias}] has is_hidden set to true on indices [{}] but does not have is_hidden set to true on indices [{}]; alias must have the same is_hidden setting on all indices",
            names(&hidden),
            names(&visible)
        )));
    }
    let (system, regular): (Vec<&&AliasHolder>, Vec<&&AliasHolder>) = indices.iter().partition(|h| h.system);
    if !system.is_empty() && !regular.is_empty() {
        let mut enforced: Vec<&str> =
            system.iter().filter(|h| h.created >= SYSTEM_INDEX_ENFORCEMENT_INDEX_VERSION).map(|h| h.index).collect();
        if !enforced.is_empty() {
            enforced.sort();
            let mut others: Vec<&str> = regular.iter().map(|h| h.index).collect();
            others.sort();
            return Err(illegal_state(format!(
                "alias [{alias}] refers to both system indices [{}] and non-system indices: [{}], but aliases must refer to either system or non-system indices, not both",
                enforced.join(", "),
                others.join(", ")
            )));
        }
    }
    Ok(())
}

/// The outcome of MetadataIndexAliasesService.applyAliasActions over the
/// indices this node can change.
#[derive(Debug, Default)]
pub struct AliasUpdate {
    /// indices removed by remove_index actions
    pub removed: Vec<String>,
    /// the new metadata of every index whose aliases changed
    pub changed: Vec<IndexMetadata>,
    /// the project's data stream aliases, when they changed
    pub data_stream_aliases: Option<Vec<DataStreamAliasInfo>>,
}

impl AliasUpdate {
    pub fn is_noop(&self) -> bool {
        self.removed.is_empty() && self.changed.is_empty() && self.data_stream_aliases.is_none()
    }
}

/// The project as an alias update sees it.
pub struct AliasProject<'a> {
    /// the writable indices, by name
    pub indices: BTreeMap<String, IndexMetadata>,
    /// the indices served read-only
    pub read_only: BTreeSet<String>,
    pub streams: &'a DataStreams,
}

/// The data stream an index backs, if any.
fn parent_stream<'s>(streams: &'s DataStreams, index: &str) -> Option<&'s str> {
    streams
        .streams
        .iter()
        .find(|ds| ds.indices.iter().chain(&ds.failure_indices).any(|i| i == index))
        .map(|ds| ds.name.as_str())
}

/// validateAliasTargetIsNotDSBackingIndex
fn check_not_backing(streams: &DataStreams, index: &str) -> Result<(), EsException> {
    if let Some(ds) = parent_stream(streams, index) {
        return Err(EsException::illegal_argument(format!(
            "The provided index [{index}] is a backing index belonging to data stream [{ds}]. Data stream backing indices don't support alias operations."
        )));
    }
    Ok(())
}

/// MetadataIndexAliasesService.applyAliasActions: remove_index actions
/// first, then the others in order against the metadata as changed so far;
/// a filter is validated against its index (`validate_filter`). Each
/// change is one put of the index (version + 1), and an index whose
/// aliases end up different gets a new aliases version (one more put).
/// Indices whose aliases end up as they were are not changed.
pub fn apply_alias_actions(
    project: &AliasProject,
    actions: &[AliasAction],
    validate_filter: &dyn Fn(&IndexMetadata, &str, &[u8]) -> Result<(), EsException>,
) -> Result<AliasUpdate, EsException> {
    let streams = project.streams;
    let mut removed: Vec<String> = Vec::new();
    for action in actions {
        if let AliasAction::RemoveIndex { index } = action {
            if !project.indices.contains_key(index) && !project.read_only.contains(index) {
                return Err(EsException::index_not_found(index));
            }
            check_not_backing(streams, index)?;
            if !removed.contains(index) {
                removed.push(index.clone());
            }
        }
    }
    let mut working: BTreeMap<String, IndexMetadata> =
        project.indices.iter().filter(|(n, _)| !removed.contains(n)).map(|(n, m)| (n.clone(), m.clone())).collect();
    let taken = |name: &str, working: &BTreeMap<String, IndexMetadata>| {
        working.contains_key(name)
            || (project.read_only.contains(name) && !removed.iter().any(|r| r == name))
            || streams.streams.iter().any(|s| s.name == name)
    };
    let mut puts: BTreeMap<String, i64> = BTreeMap::new();
    let mut ds_aliases: Vec<DataStreamAliasInfo> = streams.aliases.clone();
    for action in actions {
        let index = action.index();
        if matches!(action, AliasAction::RemoveIndex { .. }) {
            continue;
        }
        // the actions on data stream aliases
        if let Some(ds) = streams.streams.iter().find(|s| s.name == index) {
            match action {
                AliasAction::AddDataStreamAlias { alias, data_stream, write_data_stream, filter } => {
                    validate_alias(alias, data_stream, None, |n| taken(n, &working))?;
                    if let Some(filter) = filter.as_deref().filter(|f| !f.is_empty()) {
                        for backing in &ds.indices {
                            let Some(meta) = working.get(backing) else {
                                if project.read_only.contains(backing) {
                                    return Err(EsException::not_supported(format!(
                                        "validating the filter of data stream alias [{alias}] against index [{backing}], which this node serves read-only, is not supported yet"
                                    )));
                                }
                                return Err(EsException::index_not_found(data_stream));
                            };
                            // IndexMode.validateAlias(null, null) has
                            // nothing to check
                            validate_filter(meta, alias, filter.as_bytes())?;
                        }
                    }
                    // ProjectMetadata.Builder.put -> DataStreamMetadata.withAlias
                    let at = ds_aliases.iter().position(|a| &a.name == alias);
                    let existing = at.map(|i| &ds_aliases[i]);
                    if let Some(updated) = alias_with(existing, alias, data_stream, *write_data_stream, filter.as_deref().map(str::as_bytes)) {
                        match at {
                            Some(i) => ds_aliases[i] = updated,
                            None => ds_aliases.push(updated),
                        }
                    }
                }
                AliasAction::RemoveDataStreamAlias { alias, data_stream, must_exist } => {
                    // DataStreamMetadata.withRemovedAlias
                    match ds_aliases.iter().position(|a| &a.name == alias) {
                        None if *must_exist == Some(true) => {
                            return Err(EsException::new("resource_not_found_exception", format!("alias [{alias}] doesn't exist"), 404));
                        }
                        None => {}
                        Some(i) => match alias_without(&ds_aliases[i], data_stream) {
                            AliasRemoval::Unchanged => {}
                            AliasRemoval::Updated(u) => ds_aliases[i] = u,
                            AliasRemoval::Deleted => {
                                ds_aliases.remove(i);
                            }
                        },
                    }
                }
                _ => return Err(EsException::internal(format!("an index alias action on data stream [{index}]"))),
            }
            continue;
        }
        if matches!(action, AliasAction::AddDataStreamAlias { .. } | AliasAction::RemoveDataStreamAlias { .. }) {
            // not a data stream: the index lookup that follows fails
            if !working.contains_key(index) {
                return Err(EsException::index_not_found(index));
            }
            return Err(EsException::internal(format!("a data stream alias action on index [{index}]")));
        }
        if !working.contains_key(index) {
            if project.read_only.contains(index) && !removed.iter().any(|r| r == index) {
                return Err(EsException::not_supported(format!(
                    "changing the aliases of index [{index}], which this node serves read-only, is not supported yet"
                )));
            }
            return Err(EsException::index_not_found(index));
        }
        check_not_backing(streams, index)?;
        match action {
            AliasAction::Add { alias, metadata, .. } => {
                validate_alias(alias, index, metadata.index_routing.as_deref(), |n| taken(n, &working))?;
                let meta = &working[index];
                // IndexMode.validateAlias
                if meta.setting("index.mode").is_some_and(|m| m.eq_ignore_ascii_case("time_series")) {
                    crate::time_series::validate_alias_routing(
                        metadata.index_routing.as_deref(),
                        metadata.search_routing.as_deref(),
                    )?;
                }
                if let Some(filter) = metadata.filter.as_deref().filter(|f| !f.is_empty()) {
                    validate_filter(meta, alias, filter)?;
                }
                if meta.aliases.get(alias) == Some(metadata) {
                    continue;
                }
                let meta = working.get_mut(index).expect("checked");
                meta.aliases.insert(alias.clone(), metadata.clone());
                *puts.entry(index.to_string()).or_default() += 1;
            }
            AliasAction::Remove { alias, must_exist, .. } => {
                let meta = working.get_mut(index).expect("checked");
                if meta.aliases.remove(alias).is_none() {
                    if *must_exist == Some(true) {
                        return Err(aliases_not_found(std::slice::from_ref(alias)));
                    }
                    continue;
                }
                *puts.entry(index.to_string()).or_default() += 1;
            }
            AliasAction::RemoveIndex { .. } | AliasAction::AddDataStreamAlias { .. } | AliasAction::RemoveDataStreamAlias { .. } => {
                unreachable!("handled above")
            }
        }
    }
    let ds_changed = ds_aliases != streams.aliases;
    let data_stream_aliases = ds_changed.then_some(ds_aliases);
    // updatedMetadata.equalsAliases(current): when no index's aliases
    // differ, the state stays as it was (after any removal); otherwise the
    // whole builder is published, indices put to no net effect included
    let differs = |name: &str, working: &BTreeMap<String, IndexMetadata>| working[name].aliases != project.indices[name].aliases;
    if !ds_changed && !puts.keys().any(|n| differs(n, &working)) {
        return Ok(AliasUpdate { removed, changed: Vec::new(), data_stream_aliases: None });
    }
    let mut changed = Vec::new();
    for (name, n) in puts {
        let bump = differs(&name, &working);
        let mut meta = working.remove(&name).expect("an index put is in the working set");
        let before = &project.indices[&name];
        meta.version = before.version + n;
        if bump {
            meta.aliases_version = before.aliases_version + 1;
            meta.version += 1;
        }
        changed.push(meta);
    }
    Ok(AliasUpdate { removed, changed, data_stream_aliases })
}

/// ProjectMetadata.withAddedIndex for a new index's aliases: no index or
/// data stream may have an alias's name (ensureNoNameCollision).
pub fn check_new_index_aliases(meta: &IndexMetadata, taken_by_index: impl Fn(&str) -> bool, streams: &DataStreams) -> Result<(), EsException> {
    for alias in meta.aliases.keys() {
        if taken_by_index(alias) {
            return Err(EsException::illegal_argument(format!("index with name [{alias}] already exists")));
        }
        if streams.streams.iter().any(|s| &s.name == alias) {
            return Err(EsException::illegal_argument(format!("data stream with name [{alias}] already exists")));
        }
        if streams.has_alias(alias) {
            return Err(illegal_state(format!("data stream alias and indices alias have the same name ({alias})")));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use es_codec::index_metadata::{IndexState, SettingValue};

    fn index(name: &str) -> IndexMetadata {
        IndexMetadata {
            name: name.into(),
            version: 4,
            transport_version: "x".into(),
            mapping_version: 1,
            settings_version: 1,
            aliases_version: 1,
            routing_num_shards: 1024,
            state: IndexState::Open,
            settings: BTreeMap::from([("index.uuid".to_string(), SettingValue::Str(format!("{name}-uuid")))]),
            mapping: None,
            aliases: BTreeMap::new(),
            primary_terms: vec![1],
            in_sync_allocations: BTreeMap::new(),
            mappings_updated_version: 0,
            system: false,
            rollover_infos: BTreeMap::new(),
            stats: None,
            write_load_forecast: None,
            shard_size_forecast: None,
        }
    }

    fn add(index: &str, alias: &str, metadata: AliasMetadata) -> AliasAction {
        AliasAction::Add { index: index.into(), alias: alias.into(), metadata }
    }

    fn no_filter_check(_: &IndexMetadata, _: &str, _: &[u8]) -> Result<(), EsException> {
        Ok(())
    }

    #[test]
    fn each_change_is_a_put_and_the_aliases_version_moves_once() {
        let streams = DataStreams::default();
        let project = AliasProject {
            indices: BTreeMap::from([("i1".into(), index("i1")), ("i2".into(), index("i2"))]),
            read_only: BTreeSet::new(),
            streams: &streams,
        };
        let actions = [
            add("i1", "a", AliasMetadata::default()),
            add("i1", "b", AliasMetadata { write_index: Some(true), ..Default::default() }),
            // add then remove: no net change on i2
            add("i2", "c", AliasMetadata::default()),
            AliasAction::Remove { index: "i2".into(), alias: "c".into(), must_exist: None },
        ];
        let u = apply_alias_actions(&project, &actions, &no_filter_check).unwrap();
        assert_eq!(u.changed.len(), 2);
        let i1 = &u.changed[0];
        assert_eq!((i1.version, i1.aliases_version), (4 + 2 + 1, 2));
        assert_eq!(i1.aliases.keys().collect::<Vec<_>>(), ["a", "b"]);
        // i2 was put twice for no net change: published with the others,
        // its aliases version unchanged
        let i2 = &u.changed[1];
        assert_eq!((i2.version, i2.aliases_version, i2.aliases.len()), (4 + 2, 1, 0));
        // an unchanged alias is no put at all
        let project = AliasProject { indices: BTreeMap::from([("i1".into(), i1.clone())]), ..project };
        assert!(apply_alias_actions(&project, &[add("i1", "a", AliasMetadata::default())], &no_filter_check).unwrap().is_noop());
    }

    #[test]
    fn validation_follows_elasticsearch() {
        let streams = DataStreams::default();
        let project =
            AliasProject { indices: BTreeMap::from([("i1".into(), index("i1"))]), read_only: BTreeSet::new(), streams: &streams };
        let err = |a: AliasAction| apply_alias_actions(&project, &[a], &no_filter_check).unwrap_err();
        assert_eq!(
            err(add("i1", "i1", AliasMetadata::default())).reason,
            "Invalid alias name [i1]: an index, data stream, ESQL view, or ESQL dataset exists with the same name as the alias"
        );
        assert_eq!(err(add("i1", "_a", AliasMetadata::default())).reason, "Invalid alias name [_a]: must not start with '_', '-', or '+'");
        let routing = AliasMetadata { index_routing: Some("1,2".into()), ..Default::default() };
        assert_eq!(err(add("i1", "a", routing)).reason, "alias [a] has several index routing values associated with it");
        assert_eq!(err(add("nope", "a", AliasMetadata::default())).reason, "no such index [nope]");
        let e = err(AliasAction::Remove { index: "i1".into(), alias: "a".into(), must_exist: Some(true) });
        assert_eq!((e.status, e.reason.as_str()), (404, "aliases [a] missing"));
        // remove_index first: the index name is then free for an alias
        let u = apply_alias_actions(
            &AliasProject {
                indices: BTreeMap::from([("i1".into(), index("i1")), ("i2".into(), index("i2"))]),
                read_only: BTreeSet::new(),
                streams: &streams,
            },
            &[add("i2", "i1", AliasMetadata::default()), AliasAction::RemoveIndex { index: "i1".into() }],
            &no_filter_check,
        )
        .unwrap();
        assert_eq!(u.removed, ["i1"]);
        assert_eq!(u.changed[0].aliases.keys().collect::<Vec<_>>(), ["i1"]);
    }

    #[test]
    fn project_checks_report_like_elasticsearch() {
        let streams = DataStreams::default();
        let w = AliasMetadata { write_index: Some(true), ..Default::default() };
        let mut a = index("a");
        a.aliases.insert("x".into(), w.clone());
        let mut b = index("b");
        b.aliases.insert("x".into(), w);
        let e = validate_project(&[AliasHolder::of(&a), AliasHolder::of(&b)], &streams).unwrap_err();
        assert_eq!((e.status, e.reason.as_str()), (500, "alias [x] has more than one write index [a,b]"));
        // HashSet<Index> order (name and UUID hashes): three indices with the
        // UUIDs ES gave them, and the order ES reported
        let three: Vec<IndexMetadata> = [("zzv0a", "JbymgK_vSEmKMgc9Hp5Gfg"), ("zzv0b", "w2jUBcqESdadUJxbF_mD5g"), ("zzv0c", "BA1LVH72Trmgh8QnTEB1eA")]
            .into_iter()
            .map(|(n, u)| {
                let mut m = index(n);
                m.settings.insert("index.uuid".into(), SettingValue::Str(u.into()));
                m.aliases.insert("zzval".into(), AliasMetadata { write_index: Some(true), ..Default::default() });
                m
            })
            .collect();
        let holders: Vec<AliasHolder> = three.iter().map(AliasHolder::of).collect();
        let e = validate_project(&holders, &streams).unwrap_err();
        assert_eq!(e.reason, "alias [zzval] has more than one write index [zzv0a,zzv0c,zzv0b]");
        b.aliases.insert("x".into(), AliasMetadata { is_hidden: Some(true), ..Default::default() });
        a.aliases.insert("x".into(), AliasMetadata::default());
        let e = validate_project(&[AliasHolder::of(&a), AliasHolder::of(&b)], &streams).unwrap_err();
        assert_eq!(
            e.reason,
            "alias [x] has is_hidden set to true on indices [b] but does not have is_hidden set to true on indices [a]; alias must have the same is_hidden setting on all indices"
        );
        let mut c = index("c");
        c.aliases.insert("a".into(), AliasMetadata::default());
        let e = validate_project(&[AliasHolder::of(&index("a")), AliasHolder::of(&c)], &streams).unwrap_err();
        assert_eq!(
            e.reason,
            "index, alias, data stream, view, and dataset names need to be unique, but the following duplicates were found [a (alias of [c/c-uuid]) conflicts with index]"
        );
    }
}
