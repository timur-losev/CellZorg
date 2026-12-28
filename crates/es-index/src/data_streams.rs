// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   cluster/metadata/MetadataCreateDataStreamService.java (createDataStream,
//     createBackingIndex, lookupTemplateForDataStream, resolveDataStreamLifecycle,
//     resolveDataStreamOptions)
//   cluster/metadata/DataStream.java (the constructor's defaults, toXContent,
//     getDefaultBackingIndexName, addBackingIndex, addFailureStoreIndex,
//     removeBackingIndex, removeFailureStoreIndex)
//   cluster/metadata/DataStreamAction.java (Type)
//   cluster/metadata/MetadataDataStreamsService.java (updateDataLifecycle,
//     updateDataStreamOptions, validateDataStream; DataStream.isInternal)
//   cluster/metadata/DataStreamMetadata.java (toXContentChunked, withAlias,
//     withRemovedDataStream, withRemovedAlias)
//   cluster/metadata/DataStreamAlias.java (update, removeDataStream, toXContent)
//   cluster/metadata/DataStreamLifecycle.java (toXContent)
//   cluster/metadata/DataStreamFailureStoreDefinition.java (DATA_STREAM_FAILURE_STORE_SETTINGS,
//     SUPPORTED_USER_SETTINGS, SUPPORTED_USER_SETTINGS_PREFIXES, filterUserDefinedSettings)
//   cluster/metadata/ProjectMetadata.java (retrieveIndexModeFromTemplate)
//   action/admin/indices/rollover/MetadataRolloverService.java
//     (HIDDEN_INDEX_SETTINGS)
//   action/admin/indices/create/AutoCreateAction.java (resolveTemplate, the
//     data stream branch of CreateIndexTask.execute)
//
// Data streams in the default project's "data_stream" custom:
// {"data_stream": {name: DataStream}, "data_stream_aliases": {name:
// DataStreamAlias}}. A data stream created here is put into that tree with
// the gateway form DataStream.toXContent writes (mappings compressed);
// the entries already there, Elasticsearch's included, are kept as they
// are. The map is an ImmutableOpenMap in Elasticsearch, written in the
// order of an HPPC hash map with per-JVM hashing; here a new entry goes in
// by name, as index metadata writes its aliases.
//
// Creating one: the name checks in Elasticsearch's order, the matching
// composable template (which must be a data stream template), then the
// first backing index .ds-<name>-<uuuu.MM.dd>-000001 created hidden from
// that template (create_index_locked with the data stream's name), and the
// data stream published with it. Not modelled, each refused explicitly or
// absent from this node: system data streams (no system data stream
// descriptor is registered here), the failure store (its indices are
// created on first failure, never at creation here), the data stream
// lifecycle only mode (data_streams.lifecycle_only.mode, unset).

use es_codec::index_metadata::compress;
use es_codec::smile::{self, SmileValue};
use es_codec::smile_gen::SmileGenerator;

use crate::errors::EsException;
use crate::gateway::{DataStreamAliasInfo, GatewayState};
use core_codec_lucene::java_hash::JavaHashSet;
use crate::index_templates::{
    find_v2_template, resolve_data_stream_options, resolve_lifecycle, resolve_settings, ComposableIndexTemplate, Templates,
};
use crate::templates::setting_value_text;
use crate::lifecycle_template::LifecycleTemplate;

/// DataStreamMetadata.TYPE, the project custom
pub const DATA_STREAM_CUSTOM: &str = "data_stream";
/// DataStreamMetadata.DATA_STREAM_ALIASES
const DATA_STREAM_ALIASES: &str = "data_stream_aliases";
/// DataStream.TIMESTAMP_FIELD_NAME
pub const TIMESTAMP_FIELD_NAME: &str = "@timestamp";

/// What IndicesService::auto_create made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoCreated {
    Index,
    DataStream,
}

/// DataStream.getDefaultBackingIndexName(dataStreamName, generation, epochMillis):
/// `.ds-<name>-<uuuu.MM.dd>-<generation, 6 digits>` for the UTC day of
/// `epoch_millis`.
pub fn default_backing_index_name(data_stream: &str, generation: u64, epoch_millis: i64) -> String {
    let day = es_data::date::DateFormatter::for_pattern("uuuu.MM.dd")
        .expect("a valid pattern")
        .format_millis(epoch_millis)
        .expect("a current time prints");
    format!("{}{data_stream}-{day}-{generation:06}", crate::index_templates::BACKING_INDEX_PREFIX)
}

/// DataStream.getDefaultFailureStoreName(dataStreamName, generation,
/// epochMillis): `.fs-<name>-<uuuu.MM.dd>-<generation, 6 digits>`.
pub fn default_failure_store_name(data_stream: &str, generation: u64, epoch_millis: i64) -> String {
    let backing = default_backing_index_name(data_stream, generation, epoch_millis);
    format!("{}{}", crate::index_templates::FAILURE_STORE_PREFIX, &backing[crate::index_templates::BACKING_INDEX_PREFIX.len()..])
}

/// DataStreamFailureStoreDefinition.DATA_STREAM_FAILURE_STORE_SETTINGS (the
/// node setting data_streams.failure_store.refresh_interval is not
/// supported here, so no refresh interval is added): a hidden index of
/// failure store version 1 with zero or one replica.
pub(crate) fn failure_store_index_settings() -> std::collections::BTreeMap<String, crate::settings::SettingRaw> {
    use crate::settings::SettingRaw;
    std::collections::BTreeMap::from([
        (crate::settings::INDEX_HIDDEN.to_string(), SettingRaw::Str("true".into())),
        (crate::settings::INDEX_FAILURE_STORE_VERSION.to_string(), SettingRaw::Str(FAILURE_STORE_DEFINITION_VERSION.to_string())),
        (crate::settings::INDEX_AUTO_EXPAND_REPLICAS.to_string(), SettingRaw::Str("0-1".into())),
    ])
}

/// DataStreamFailureStoreDefinition.FAILURE_STORE_DEFINITION_VERSION
pub const FAILURE_STORE_DEFINITION_VERSION: i32 = 1;

/// DataStreamFailureStoreDefinition.filterUserDefinedSettings: whether a
/// template's or provider's setting reaches a failure index
/// (SUPPORTED_USER_SETTINGS and SUPPORTED_USER_SETTINGS_PREFIXES).
pub(crate) fn failure_store_setting_supported(key: &str) -> bool {
    const SUPPORTED: [&str; 6] = [
        "index.routing.allocation.include._tier_preference",
        crate::settings::INDEX_HIDDEN,
        crate::settings::INDEX_FAILURE_STORE_VERSION,
        "index.number_of_shards",
        "index.refresh_interval",
        "index.allocation.existing_shards_allocator",
    ];
    const PREFIXES: [&str; 3] = ["index.routing.allocation.require.", "index.routing.allocation.include.", "index.routing.allocation.exclude."];
    SUPPORTED.contains(&key) || PREFIXES.iter().any(|p| key.starts_with(p))
}

/// DataStream.rolloverFailureStore, then
/// MetadataDataStreamsService.setRolloverOnWrite(false) for the failure
/// store, in the stored form: the new failure index appended to
/// failure_indices (which DataStream.toXContent writes after
/// allow_custom_routing once there is one), the generation given and
/// failure_rollover_on_write false; every other member as it was.
pub(crate) fn rolled_over_failure_store(ds: &SmileValue, write_index: (&str, &str), generation: u64) -> SmileValue {
    let SmileValue::Object(fields) = ds else { return ds.clone() };
    let entry = SmileValue::Object(vec![
        ("index_name".into(), SmileValue::String(write_index.0.to_string())),
        ("index_uuid".into(), SmileValue::String(write_index.1.to_string())),
    ]);
    let has_list = fields.iter().any(|(k, _)| k == "failure_indices");
    let mut out: Vec<(String, SmileValue)> = Vec::with_capacity(fields.len() + 1);
    for (k, v) in fields {
        match k.as_str() {
            "failure_indices" => {
                let mut list = match v {
                    SmileValue::Array(list) => list.clone(),
                    _ => Vec::new(),
                };
                list.push(entry.clone());
                out.push((k.clone(), SmileValue::Array(list)));
            }
            "generation" => out.push((k.clone(), SmileValue::Long(generation as i64))),
            "failure_rollover_on_write" => out.push((k.clone(), SmileValue::Bool(false))),
            "allow_custom_routing" if !has_list => {
                out.push((k.clone(), v.clone()));
                out.push(("failure_indices".into(), SmileValue::Array(vec![entry.clone()])));
            }
            _ => out.push((k.clone(), v.clone())),
        }
    }
    SmileValue::Object(out)
}

/// DataStream.removeBackingIndex and removeFailureStoreIndex in the stored
/// form, the caller having checked the index is one of the list's and (for
/// the backing indices) not the write index: the index taken out of
/// `indices` or `failure_indices` (which is not written once empty), the
/// generation incremented, and the failure store's rollover_on_write set
/// to whether its write index was the one removed.
pub(crate) fn without_index(ds: &SmileValue, index: &str, failure_store: bool) -> SmileValue {
    let SmileValue::Object(fields) = ds else { return ds.clone() };
    let list_key = if failure_store { "failure_indices" } else { "indices" };
    let named = |e: &SmileValue| e.get("index_name").and_then(SmileValue::as_str) == Some(index);
    let was_write = fields
        .iter()
        .find(|(k, _)| k == list_key)
        .and_then(|(_, v)| match v {
            SmileValue::Array(list) => list.last().map(named),
            _ => None,
        })
        .unwrap_or(false);
    let mut out: Vec<(String, SmileValue)> = Vec::with_capacity(fields.len());
    for (k, v) in fields {
        match k.as_str() {
            key if key == list_key => {
                let list: Vec<SmileValue> = match v {
                    SmileValue::Array(list) => list.iter().filter(|e| !named(e)).cloned().collect(),
                    _ => Vec::new(),
                };
                if !(failure_store && list.is_empty()) {
                    out.push((k.clone(), SmileValue::Array(list)));
                }
            }
            "generation" => out.push((k.clone(), SmileValue::Long(stored_generation(v) + 1))),
            // setRolloverOnWrite(the write index was removed)
            "failure_rollover_on_write" if failure_store => out.push((k.clone(), SmileValue::Bool(was_write))),
            _ => out.push((k.clone(), v.clone())),
        }
    }
    SmileValue::Object(out)
}

/// DataStream.unsafeAddBackingIndex and addFailureStoreIndex in the stored
/// form: the index put first in `indices` or `failure_indices` (written
/// after allow_custom_routing once there is one), the generation
/// incremented.
pub(crate) fn with_index_added(ds: &SmileValue, index: (&str, &str), failure_store: bool) -> SmileValue {
    let SmileValue::Object(fields) = ds else { return ds.clone() };
    let entry = SmileValue::Object(vec![
        ("index_name".into(), SmileValue::String(index.0.to_string())),
        ("index_uuid".into(), SmileValue::String(index.1.to_string())),
    ]);
    let list_key = if failure_store { "failure_indices" } else { "indices" };
    let has_list = fields.iter().any(|(k, _)| k == list_key);
    let mut out: Vec<(String, SmileValue)> = Vec::with_capacity(fields.len() + 1);
    for (k, v) in fields {
        match k.as_str() {
            key if key == list_key => {
                let mut list = vec![entry.clone()];
                if let SmileValue::Array(existing) = v {
                    list.extend(existing.iter().cloned());
                }
                out.push((k.clone(), SmileValue::Array(list)));
            }
            "generation" => out.push((k.clone(), SmileValue::Long(stored_generation(v) + 1))),
            "allow_custom_routing" if failure_store && !has_list => {
                out.push((k.clone(), v.clone()));
                out.push(("failure_indices".into(), SmileValue::Array(vec![entry.clone()])));
            }
            _ => out.push((k.clone(), v.clone())),
        }
    }
    SmileValue::Object(out)
}

/// A stored generation (an int or a long in the Smile form).
fn stored_generation(v: &SmileValue) -> i64 {
    match v {
        SmileValue::Int(i) => i64::from(*i),
        SmileValue::Long(l) => *l,
        _ => 0,
    }
}

/// The data stream with its failure store marked rollover_on_write
/// (DataStreamIndices.setRolloverOnWrite for the failure indices).
pub(crate) fn with_failure_rollover_on_write(ds: &SmileValue) -> SmileValue {
    let SmileValue::Object(fields) = ds else { return ds.clone() };
    SmileValue::Object(
        fields
            .iter()
            .map(|(k, v)| if k == "failure_rollover_on_write" { (k.clone(), SmileValue::Bool(true)) } else { (k.clone(), v.clone()) })
            .collect(),
    )
}

/// DataStreamAction.Type: what a modify data stream action does with the
/// index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataStreamActionType {
    AddBackingIndex,
    RemoveBackingIndex,
    DeleteBackingIndex,
}

/// DataStreamAction: one action of a modify data stream request, on the
/// backing indices or (failure_store) the failure store indices; a data
/// stream the request did not give is null.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataStreamAction {
    pub kind: DataStreamActionType,
    pub data_stream: Option<String>,
    pub index: String,
    pub failure_store: bool,
}

/// The index names a stored data stream lists under `indices` or
/// `failure_indices`, oldest first.
pub(crate) fn stored_index_names(ds: &SmileValue, failure_store: bool) -> Vec<String> {
    match ds.get(if failure_store { "failure_indices" } else { "indices" }) {
        Some(SmileValue::Array(list)) => {
            list.iter().filter_map(|e| e.get("index_name").and_then(SmileValue::as_str).map(str::to_string)).collect()
        }
        _ => Vec::new(),
    }
}

/// The resource_already_exists_exception of a data stream name.
fn already_exists(name: &str) -> EsException {
    EsException::new("resource_already_exists_exception", format!("data_stream [{name}] already exists"), 400)
}

/// The checks createDataStream makes on the name before it looks up the
/// template: not a data stream yet, a valid index or alias name, lower
/// case, neither backing nor failure store prefix.
pub(crate) fn check_new_data_stream_name(name: &str, existing: &crate::gateway::DataStreams) -> Result<(), EsException> {
    if existing.streams.iter().any(|s| s.name == name) {
        return Err(already_exists(name));
    }
    // MetadataCreateIndexService.validateIndexOrAliasName
    crate::aliases::validate_index_or_alias_name(name)
        .map_err(|description| EsException::illegal_argument(format!("data_stream [{name}] {description}")))?;
    if name.to_lowercase() != name {
        return Err(EsException::illegal_argument(format!("data_stream [{name}] must be lowercase")));
    }
    for prefix in [crate::index_templates::BACKING_INDEX_PREFIX, crate::index_templates::FAILURE_STORE_PREFIX] {
        if name.starts_with(prefix) {
            return Err(EsException::illegal_argument(format!("data_stream [{name}] must not start with '{prefix}'")));
        }
    }
    Ok(())
}

/// MetadataCreateDataStreamService.lookupTemplateForDataStream: the
/// composable template findV2Template picks for the name, which must be a
/// data stream template.
pub(crate) fn lookup_template_for_data_stream(templates: &Templates, name: &str) -> Result<(String, ComposableIndexTemplate), EsException> {
    let Some(winner) = find_v2_template(templates, &templates.index, name, false)? else {
        return Err(EsException::illegal_argument(format!("no matching index template found for data stream [{name}]")));
    };
    let template = templates.index_template(&winner).expect("the winner is a template").clone();
    if template.data_stream.is_none() {
        return Err(EsException::illegal_argument(format!(
            "matching index template [{winner}] for data stream [{name}] has no data stream template"
        )));
    }
    Ok((winner, template))
}

/// The DataStream createDataStream builds for a new data stream with its
/// first backing index, in DataStream.toXContent's gateway form: generation
/// 1, the template's _meta, hidden and custom routing as the template's
/// data stream template says, the template's index mode
/// (retrieveIndexModeFromTemplate), its composed lifecycle, no settings or
/// mappings of its own, no failure indices (the failure store marked for a
/// rollover on its first write) and the options its templates compose to
/// (resolveDataStreamOptions, built; left out when empty).
pub(crate) fn new_data_stream(
    name: &str,
    template: &ComposableIndexTemplate,
    templates: &Templates,
    backing_index: (&str, &str),
) -> Result<SmileValue, EsException> {
    let ds = template.data_stream.as_ref().expect("a data stream template");
    let index_mode = template_index_mode(template, templates)?;
    let lifecycle = resolve_lifecycle(template, templates);
    let failure_store = resolve_data_stream_options(template, templates).and_then(|b| b.build());
    let mut g = SmileGenerator::new();
    g.start_object();
    g.field_string("name", name);
    g.field_name("timestamp_field").start_object();
    g.field_string("name", TIMESTAMP_FIELD_NAME);
    g.end_object();
    g.field_name("indices").start_array();
    // Index.toXContent
    g.start_object();
    g.field_string("index_name", backing_index.0);
    g.field_string("index_uuid", backing_index.1);
    g.end_object();
    g.end_array();
    g.field_long("generation", 1);
    if let Some(meta) = &template.meta {
        g.field_name("_meta").json(meta);
    }
    g.field_bool("hidden", ds.hidden);
    g.field_bool("replicated", false);
    g.field_bool("system", false);
    g.field_bool("allow_custom_routing", ds.allow_custom_routing);
    // the failure store's indices are created on its first write
    g.field_bool("failure_rollover_on_write", true);
    if let Some(f) = &failure_store {
        g.field_name("options").json(&crate::data_stream_options::options_json(f));
    }
    if let Some(mode) = index_mode {
        g.field_string("index_mode", mode);
    }
    if let Some(l) = &lifecycle {
        // DataStreamLifecycle.toXContent without rollover or effective
        // retention: the reset values of the composition are gone
        g.field_name("lifecycle").json(&l.to_json(false, false));
    }
    g.field_bool("rollover_on_write", false);
    g.field_name("settings").start_object();
    g.end_object();
    // ComposableIndexTemplate.EMPTY_MAPPINGS, compressed (binary gateway form)
    g.field_name("mappings").binary(&compress(b"{}"));
    g.end_object();
    Ok(smile::decode_tree(&g.finish()).expect("generated smile decodes"))
}

/// ProjectMetadata.retrieveIndexModeFromTemplate: the index mode the
/// template's resolved settings name, None for none.
pub(crate) fn template_index_mode(template: &ComposableIndexTemplate, templates: &Templates) -> Result<Option<&'static str>, EsException> {
    let settings = resolve_settings(template, templates)?;
    Ok(match settings.get(crate::settings::INDEX_MODE) {
        Some(Some(v)) => Some(crate::settings::index_mode_from_string(&setting_value_text(v))?.name()),
        _ => None,
    })
}

/// DataStream.unsafeRollover in the stored form: the new write index
/// appended, the generation given, the template's index mode (none when
/// it names none), no auto sharding event (auto sharding is not applicable
/// here) and rollover_on_write false; every other member as it was, in
/// DataStream.toXContent's order.
pub(crate) fn rolled_over_data_stream(ds: &SmileValue, write_index: (&str, &str), generation: u64, index_mode: Option<&str>) -> SmileValue {
    let SmileValue::Object(fields) = ds else { return ds.clone() };
    let mut out: Vec<(String, SmileValue)> = Vec::with_capacity(fields.len() + 1);
    let mut mode_written = false;
    let put_mode = |out: &mut Vec<(String, SmileValue)>, written: &mut bool| {
        if !*written {
            if let Some(mode) = index_mode {
                out.push(("index_mode".into(), SmileValue::String(mode.to_string())));
            }
            *written = true;
        }
    };
    for (k, v) in fields {
        match k.as_str() {
            "indices" => {
                let mut list = match v {
                    SmileValue::Array(list) => list.clone(),
                    _ => Vec::new(),
                };
                list.push(SmileValue::Object(vec![
                    ("index_name".into(), SmileValue::String(write_index.0.to_string())),
                    ("index_uuid".into(), SmileValue::String(write_index.1.to_string())),
                ]));
                out.push((k.clone(), SmileValue::Array(list)));
            }
            "generation" => out.push((k.clone(), SmileValue::Long(generation as i64))),
            "index_mode" => put_mode(&mut out, &mut mode_written),
            // the members after index_mode
            "lifecycle" | "rollover_on_write" | "auto_sharding" | "settings" | "mappings" => {
                put_mode(&mut out, &mut mode_written);
                match k.as_str() {
                    "rollover_on_write" => out.push((k.clone(), SmileValue::Bool(false))),
                    "auto_sharding" => {}
                    _ => out.push((k.clone(), v.clone())),
                }
            }
            _ => out.push((k.clone(), v.clone())),
        }
    }
    SmileValue::Object(out)
}

/// DataStream.unsafeAddBackingIndex: the data stream with `index` first in
/// its backing indices and the given generation, every other member as it
/// was.
pub(crate) fn with_past_backing_index(ds: &SmileValue, index: (&str, &str), generation: u64) -> SmileValue {
    let SmileValue::Object(fields) = ds else { return ds.clone() };
    let fields = fields
        .iter()
        .map(|(k, v)| match k.as_str() {
            "indices" => {
                let mut list = vec![SmileValue::Object(vec![
                    ("index_name".into(), SmileValue::String(index.0.to_string())),
                    ("index_uuid".into(), SmileValue::String(index.1.to_string())),
                ])];
                if let SmileValue::Array(existing) = v {
                    list.extend(existing.iter().cloned());
                }
                (k.clone(), SmileValue::Array(list))
            }
            "generation" => (k.clone(), SmileValue::Long(generation as i64)),
            _ => (k.clone(), v.clone()),
        })
        .collect();
    SmileValue::Object(fields)
}

/// The data stream with its backing indices marked rollover_on_write
/// (DataStreamIndices.setRolloverOnWrite), every other member as it was.
pub(crate) fn with_rollover_on_write(ds: &SmileValue) -> SmileValue {
    let SmileValue::Object(fields) = ds else { return ds.clone() };
    SmileValue::Object(
        fields
            .iter()
            .map(|(k, v)| if k == "rollover_on_write" { (k.clone(), SmileValue::Bool(true)) } else { (k.clone(), v.clone()) })
            .collect(),
    )
}

/// DataStream.copy().setDataStreamOptions(...) in the stored form: the
/// options replaced, or removed for none, in DataStream.toXContent's place
/// for them (after the failure store's members, before index_mode); every
/// other member as it was.
pub(crate) fn with_options(ds: &SmileValue, failure_store: Option<&crate::data_stream_options::FailureStore>) -> SmileValue {
    let SmileValue::Object(fields) = ds else { return ds.clone() };
    let mut out: Vec<(String, SmileValue)> = fields.iter().filter(|(k, _)| k != "options").cloned().collect();
    if let Some(f) = failure_store {
        let mut g = SmileGenerator::new();
        g.json(&crate::data_stream_options::options_json(f));
        let value = smile::decode_tree(&g.finish()).expect("generated smile decodes");
        // DataStream.toXContent's members before the options
        const BEFORE: [&str; 13] = [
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
        ];
        let at = out.iter().rposition(|(k, _)| BEFORE.contains(&k.as_str())).map_or(0, |i| i + 1);
        out.insert(at, ("options".to_string(), value));
    }
    SmileValue::Object(out)
}

/// DataStream.copy().setLifecycle in the stored form: the lifecycle as
/// DataStreamLifecycle.toXContent writes it, after the index mode, or none.
pub(crate) fn with_lifecycle(ds: &SmileValue, lifecycle: Option<&LifecycleTemplate>) -> SmileValue {
    let SmileValue::Object(fields) = ds else { return ds.clone() };
    let mut out: Vec<(String, SmileValue)> = fields.iter().filter(|(k, _)| k != "lifecycle").cloned().collect();
    if let Some(l) = lifecycle {
        let mut g = SmileGenerator::new();
        g.json(&l.to_json(false, false));
        let value = smile::decode_tree(&g.finish()).expect("generated smile decodes");
        // DataStream.toXContent's members before the lifecycle
        const BEFORE: [&str; 14] = [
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
        ];
        let at = out.iter().rposition(|(k, _)| BEFORE.contains(&k.as_str())).map_or(0, |i| i + 1);
        out.insert(at, ("lifecycle".to_string(), value));
    }
    SmileValue::Object(out)
}

/// DataStreamMetadata with a data stream put: the project's custom (or an
/// empty one) with `ds` under its name, the other entries unchanged.
pub(crate) fn with_data_stream(custom: Option<&SmileValue>, name: &str, ds: SmileValue) -> SmileValue {
    let mut fields = match custom {
        Some(SmileValue::Object(fields)) => fields.clone(),
        _ => Vec::new(),
    };
    let streams_at = match fields.iter().position(|(k, _)| k == DATA_STREAM_CUSTOM) {
        Some(at) => at,
        None => {
            fields.insert(0, (DATA_STREAM_CUSTOM.to_string(), SmileValue::Object(Vec::new())));
            0
        }
    };
    if let SmileValue::Object(streams) = &mut fields[streams_at].1 {
        match streams.iter_mut().find(|(k, _)| k == name) {
            Some((_, slot)) => *slot = ds,
            None => {
                let at = streams.iter().position(|(k, _)| k.as_str() > name).unwrap_or(streams.len());
                streams.insert(at, (name.to_string(), ds));
            }
        }
    }
    if !fields.iter().any(|(k, _)| k == DATA_STREAM_ALIASES) {
        fields.push((DATA_STREAM_ALIASES.to_string(), SmileValue::Object(Vec::new())));
    }
    SmileValue::Object(fields)
}

/// DataStreamMetadata.withRemovedDataStream for each name: the entries
/// removed, each data stream alias without them (DataStreamAlias.
/// removeDataStream; an alias left with no data stream is removed), the
/// rest unchanged.
pub(crate) fn without_data_streams(custom: Option<&SmileValue>, names: &[String]) -> Result<SmileValue, EsException> {
    let Some(SmileValue::Object(fields)) = custom else {
        return Ok(SmileValue::Object(Vec::new()));
    };
    let mut aliases = stored_aliases(custom)?;
    let before = aliases.clone();
    for name in names {
        aliases = aliases
            .into_iter()
            .filter_map(|a| match alias_without(&a, name) {
                AliasRemoval::Unchanged => Some(a),
                AliasRemoval::Updated(u) => Some(u),
                AliasRemoval::Deleted => None,
            })
            .collect();
    }
    let mut fields = fields.clone();
    for (k, v) in fields.iter_mut() {
        if k == DATA_STREAM_CUSTOM {
            if let SmileValue::Object(streams) = v {
                streams.retain(|(n, _)| !names.contains(n));
            }
        }
    }
    let out = SmileValue::Object(fields);
    if aliases == before {
        return Ok(out);
    }
    Ok(with_data_stream_aliases(Some(&out), &aliases))
}

/// The data stream aliases of a DataStreamMetadata custom, as stored.
pub(crate) fn stored_aliases(custom: Option<&SmileValue>) -> Result<Vec<DataStreamAliasInfo>, EsException> {
    match custom {
        Some(c) => crate::gateway::data_stream_aliases(&c.to_json()).map_err(|e| EsException::internal(e.to_string())),
        None => Ok(Vec::new()),
    }
}

/// DataStreamAlias.toXContent as the gateway writes it (binary): its data
/// streams, its write data stream when set, and each data stream's filter
/// compressed.
fn alias_entry(a: &DataStreamAliasInfo) -> SmileValue {
    let mut fields = vec![(
        "data_streams".to_string(),
        SmileValue::Array(a.data_streams.iter().map(|d| SmileValue::String(d.clone())).collect()),
    )];
    if let Some(w) = &a.write_data_stream {
        fields.push(("write_data_stream".to_string(), SmileValue::String(w.clone())));
    }
    let filters = a.filters.iter().map(|(ds, f)| (ds.clone(), SmileValue::Binary(compress(f)))).collect();
    fields.push(("filters".to_string(), SmileValue::Object(filters)));
    SmileValue::Object(fields)
}

/// DataStreamMetadata with these data stream aliases: an entry that stays
/// keeps its place (rewritten only when it changed), a new one goes in by
/// name, the others are removed.
pub(crate) fn with_data_stream_aliases(custom: Option<&SmileValue>, aliases: &[DataStreamAliasInfo]) -> SmileValue {
    let mut fields = match custom {
        Some(SmileValue::Object(fields)) => fields.clone(),
        _ => Vec::new(),
    };
    let previous = stored_aliases(custom).unwrap_or_default();
    let at = match fields.iter().position(|(k, _)| k == DATA_STREAM_ALIASES) {
        Some(at) => at,
        None => {
            fields.push((DATA_STREAM_ALIASES.to_string(), SmileValue::Object(Vec::new())));
            fields.len() - 1
        }
    };
    let SmileValue::Object(entries) = &mut fields[at].1 else {
        fields[at].1 = SmileValue::Object(aliases.iter().map(|a| (a.name.clone(), alias_entry(a))).collect());
        return SmileValue::Object(fields);
    };
    entries.retain(|(n, _)| aliases.iter().any(|a| &a.name == n));
    for a in aliases {
        match entries.iter_mut().find(|(n, _)| n == &a.name) {
            Some((_, slot)) => {
                if previous.iter().find(|p| p.name == a.name) != Some(a) {
                    *slot = alias_entry(a);
                }
            }
            None => {
                let at = entries.iter().position(|(k, _)| k.as_str() > a.name.as_str()).unwrap_or(entries.len());
                entries.insert(at, (a.name.clone(), alias_entry(a)));
            }
        }
    }
    SmileValue::Object(fields)
}

/// Two filters as maps (DataStreamAlias.update compares the parsed maps).
fn same_filter(a: &[u8], b: &[u8]) -> bool {
    match (serde_json::from_slice::<serde_json::Value>(a), serde_json::from_slice::<serde_json::Value>(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// The keys of `new HashMap<>(map)` after a put or a remove, in its
/// iteration order.
fn filter_keys_after(filters: &[(String, Vec<u8>)], put: Option<(&str, &[u8])>, remove: Option<&str>) -> Vec<(String, Vec<u8>)> {
    let mut keys = JavaHashSet::from_collection(filters.iter().map(|(k, _)| k.as_str()));
    if let Some((k, _)) = put {
        keys.insert(k);
    }
    if let Some(k) = remove {
        keys.remove(k);
    }
    keys.copy_of_map()
        .iter()
        .map(|k| {
            let value = match put {
                Some((p, f)) if p == k => f.to_vec(),
                _ => filters.iter().find(|(n, _)| n == k).map(|(_, f)| f.clone()).unwrap_or_default(),
            };
            (k.to_string(), value)
        })
        .collect()
}

/// DataStreamMetadata.withAlias's DataStreamAlias: a new alias of one data
/// stream, or DataStreamAlias.update of the existing one; None when the
/// alias stays as it is. `filter` is the filter's JSON.
pub(crate) fn alias_with(
    existing: Option<&DataStreamAliasInfo>,
    name: &str,
    data_stream: &str,
    write: Option<bool>,
    filter: Option<&[u8]>,
) -> Option<DataStreamAliasInfo> {
    // the filter as XContentHelper.convertToMap then jsonBuilder().map
    // write it back
    let filter = filter.map(|f| match serde_json::from_slice::<serde_json::Value>(f) {
        Ok(v) => serde_json::to_vec(&v).unwrap_or_else(|_| f.to_vec()),
        Err(_) => f.to_vec(),
    });
    let Some(alias) = existing else {
        return Some(DataStreamAliasInfo {
            name: name.to_string(),
            data_streams: vec![data_stream.to_string()],
            write_data_stream: (write == Some(true)).then(|| data_stream.to_string()),
            filters: filter.map(|f| vec![(data_stream.to_string(), f)]).unwrap_or_default(),
        });
    };
    let mut write_data_stream = alias.write_data_stream.clone();
    match write {
        Some(true) => write_data_stream = Some(data_stream.to_string()),
        Some(false) if write_data_stream.as_deref() == Some(data_stream) => write_data_stream = None,
        _ => {}
    }
    let orphaned = alias.filter(data_stream).is_some() && !alias.data_streams.iter().any(|d| d == data_stream);
    let filter_updated = match &filter {
        Some(f) => alias.filter(data_stream).is_none_or(|previous| !same_filter(f, previous)),
        // an orphaned filter is reset, any other one kept
        None => orphaned,
    };
    let mut streams = JavaHashSet::from_collection(alias.data_streams.iter().map(String::as_str));
    let added = !streams.contains(data_stream);
    streams.insert(data_stream);
    if !added && write_data_stream == alias.write_data_stream && !filter_updated {
        return None;
    }
    let filters = match &filter {
        Some(f) => filter_keys_after(&alias.filters, Some((data_stream, f)), None),
        None if filter_updated => filter_keys_after(&alias.filters, None, Some(data_stream)),
        None => filter_keys_after(&alias.filters, None, None),
    };
    Some(DataStreamAliasInfo {
        name: alias.name.clone(),
        data_streams: streams.iter().map(str::to_string).collect(),
        write_data_stream,
        filters,
    })
}

/// What DataStreamAlias.removeDataStream leaves.
#[derive(Debug, PartialEq)]
pub(crate) enum AliasRemoval {
    Unchanged,
    Updated(DataStreamAliasInfo),
    /// the alias pointed to that data stream only
    Deleted,
}

/// DataStreamAlias.removeDataStream (an orphaned filter of that data
/// stream is removed too)
pub(crate) fn alias_without(alias: &DataStreamAliasInfo, data_stream: &str) -> AliasRemoval {
    let mut streams = JavaHashSet::from_collection(alias.data_streams.iter().map(String::as_str));
    let removed = streams.remove(data_stream);
    if !removed && alias.filter(data_stream).is_none() {
        return AliasRemoval::Unchanged;
    }
    if streams.is_empty() {
        return AliasRemoval::Deleted;
    }
    let write_data_stream = alias.write_data_stream.clone().filter(|w| w != data_stream);
    let filters = if alias.filter(data_stream).is_some() {
        filter_keys_after(&alias.filters, None, Some(data_stream))
    } else {
        alias.filters.clone()
    };
    AliasRemoval::Updated(DataStreamAliasInfo {
        name: alias.name.clone(),
        data_streams: streams.iter().map(str::to_string).collect(),
        write_data_stream,
        filters,
    })
}

/// Put a new data stream into the project the gateway publishes next.
pub(crate) fn put_data_stream(gateway: &mut GatewayState, name: &str, ds: SmileValue) -> Result<(), EsException> {
    let custom = with_data_stream(gateway.project().and_then(|p| p.get(DATA_STREAM_CUSTOM)), name, ds);
    gateway.set_project_custom(DATA_STREAM_CUSTOM, custom).map_err(|e| EsException::internal(e.to_string()))
}

impl crate::indices::IndicesService {
    /// The project's DataStreamMetadata custom as stored, if any.
    pub fn data_stream_custom(&self) -> Option<SmileValue> {
        self.gateway.lock().unwrap().project().and_then(|p| p.get(DATA_STREAM_CUSTOM)).cloned()
    }

    /// MetadataDataStreamsService.updateDataStreamOptions: each named data
    /// stream (validateDataStream: it must exist) takes the options, or
    /// loses its own for none, in one published cluster state; a failures
    /// lifecycle the failures global retention overrides warns, unless
    /// every data stream named is internal.
    pub fn set_data_stream_options(&self, names: &[String], failure_store: Option<&crate::data_stream_options::FailureStore>) -> Result<(), EsException> {
        let mut gateway = self.gateway.lock().unwrap();
        let before = gateway.project().and_then(|p| p.get(DATA_STREAM_CUSTOM)).cloned();
        let mut custom = before.clone();
        let mut only_internal = true;
        for name in names {
            let Some(ds) = custom.as_ref().and_then(|c| c.get(DATA_STREAM_CUSTOM)).and_then(|d| d.get(name)) else {
                return Err(EsException::illegal_argument(format!("data stream [{name}] not found")));
            };
            only_internal &= matches!(ds.get("system"), Some(SmileValue::Bool(true))) || name.starts_with('.');
            let updated = with_options(ds, failure_store);
            custom = Some(with_data_stream(custom.as_ref(), name, updated));
        }
        let Some(after) = custom else { return Ok(()) };
        if names.is_empty() {
            return Ok(());
        }
        gateway.set_project_custom(DATA_STREAM_CUSTOM, after).map_err(|e| EsException::internal(e.to_string()))?;
        if let Err(e) = gateway.publish(&self.owned_metadata(None, &[]), &[]) {
            if let Some(before) = before {
                let _ = gateway.set_project_custom(DATA_STREAM_CUSTOM, before);
            }
            return Err(EsException::internal(format!("failed to publish the cluster state: {e}")));
        }
        drop(gateway);
        if let Some(l) = failure_store.and_then(|f| f.lifecycle.as_ref()) {
            if let Some(w) = l.retention_warning(self.cluster_settings().global_retention(true).as_ref(), only_internal, true) {
                es_data::header_warning::add_warning(&w);
            }
        }
        Ok(())
    }

    /// MetadataDataStreamsService.updateDataLifecycle: each named data
    /// stream (validateDataStream: it must exist) takes the lifecycle, or
    /// loses its own for none, in one published cluster state; a lifecycle
    /// the global retention overrides warns, unless every data stream named
    /// is internal.
    pub fn set_data_stream_lifecycle(&self, names: &[String], lifecycle: Option<&LifecycleTemplate>) -> Result<(), EsException> {
        let mut gateway = self.gateway.lock().unwrap();
        let before = gateway.project().and_then(|p| p.get(DATA_STREAM_CUSTOM)).cloned();
        let mut custom = before.clone();
        let mut only_internal = true;
        for name in names {
            let Some(ds) = custom.as_ref().and_then(|c| c.get(DATA_STREAM_CUSTOM)).and_then(|d| d.get(name)) else {
                return Err(EsException::illegal_argument(format!("data stream [{name}] not found")));
            };
            // DataStream.isInternal: a system or dot-prefixed data stream
            only_internal &= matches!(ds.get("system"), Some(SmileValue::Bool(true))) || name.starts_with('.');
            let updated = with_lifecycle(ds, lifecycle);
            custom = Some(with_data_stream(custom.as_ref(), name, updated));
        }
        let Some(after) = custom else { return Ok(()) };
        if names.is_empty() {
            return Ok(());
        }
        gateway.set_project_custom(DATA_STREAM_CUSTOM, after).map_err(|e| EsException::internal(e.to_string()))?;
        if let Err(e) = gateway.publish(&self.owned_metadata(None, &[]), &[]) {
            if let Some(before) = before {
                let _ = gateway.set_project_custom(DATA_STREAM_CUSTOM, before);
            }
            return Err(EsException::internal(format!("failed to publish the cluster state: {e}")));
        }
        drop(gateway);
        if let Some(l) = lifecycle {
            if let Some(w) = l.retention_warning(self.cluster_settings().global_retention(false).as_ref(), only_internal, false) {
                es_data::header_warning::add_warning(&w);
            }
        }
        Ok(())
    }

    /// TransportGetDataStreamsAction.innerOperation's template step for a
    /// data stream that is not a system one: the composable template
    /// findV2Template picks for its name and that template's resolved
    /// settings (lookupTemplateForDataStream's failures included). The
    /// index setting providers' settings are left out: none of the settings
    /// read from them (the ILM policy, prefer_ilm, the index mode) comes
    /// from a provider here.
    pub fn data_stream_template(&self, name: &str) -> Result<Option<(String, crate::templates::TemplateSettings)>, EsException> {
        let templates = self.gateway.lock().unwrap().templates();
        if find_v2_template(&templates, &templates.index, name, false)?.is_none() {
            return Ok(None);
        }
        let (winner, template) = lookup_template_for_data_stream(&templates, name)?;
        template.modelled(&winner)?;
        Ok(Some((winner.clone(), resolve_settings(&template, &templates)?)))
    }

    /// MetadataCreateDataStreamService.createDataStream (a data stream that
    /// is not a system one, without a failure store index): the name
    /// checks, the matching data stream template, then its first backing
    /// index, created hidden (MetadataRolloverService.HIDDEN_INDEX_SETTINGS)
    /// and published with the data stream. The backing index's primaries
    /// are active when this returns (ActiveShardCount.DEFAULT).
    pub fn create_data_stream(
        &self,
        name: &str,
        validate_filter: &crate::indices::FilterValidator,
        resolve_alias_name: &dyn Fn(&str) -> Result<String, EsException>,
    ) -> Result<(), EsException> {
        let gateway = self.gateway.lock().unwrap();
        self.create_data_stream_locked(gateway, name, false, validate_filter, resolve_alias_name)
    }

    /// AutoCreateAction's execute for a missing write target: when the
    /// composable template the name matches (its date math resolved, the
    /// name `req` carries) has a data stream template and `check` lets it,
    /// a data stream named `requested` (the name as the request gives it,
    /// date math and all) is created; otherwise the index `req` names,
    /// subject to `check` as auto_create_index does. Both run under one
    /// look at the cluster state.
    pub fn auto_create(
        &self,
        requested: &str,
        req: &crate::indices::CreateIndexRequest,
        validate_filter: &crate::indices::FilterValidator,
        resolve_alias_name: &dyn Fn(&str) -> Result<String, EsException>,
        check: &crate::indices::AutoCreateCheck,
    ) -> Result<AutoCreated, EsException> {
        let gateway = self.gateway.lock().unwrap();
        // resolveTemplate: findV2Template(request.index(), false), which
        // resolves the name's date math itself
        let templates = gateway.templates();
        if let Some(winner) = find_v2_template(&templates, &templates.index, &req.name, false)? {
            let template = templates.index_template(&winner).expect("the winner is a template");
            if template.data_stream.is_some() {
                check(Some((&winner, template)))?;
                self.create_data_stream_locked(gateway, requested, req.initialize_failure_store, validate_filter, resolve_alias_name)?;
                return Ok(AutoCreated::DataStream);
            }
        }
        self.create_index_locked(gateway, req, validate_filter, resolve_alias_name, Some(check), None)?;
        Ok(AutoCreated::Index)
    }

    /// TransportBulkAction.resolveFailureStoreFromTemplate: for a name no
    /// data stream holds, whether the data stream template it matches
    /// (findV2Template, its date math resolved) enables the failure store
    /// (its composed data stream options); None when no template matches
    /// or the one that does is not a data stream template.
    pub fn template_failure_store(&self, index: &str) -> Result<Option<bool>, EsException> {
        let gateway = self.gateway.lock().unwrap();
        let templates = gateway.templates();
        let Some(winner) = find_v2_template(&templates, &templates.index, index, false)? else {
            return Ok(None);
        };
        let template = templates.index_template(&winner).expect("the winner is a template");
        if template.data_stream.is_none() {
            return Ok(None);
        }
        let options = crate::index_templates::resolve_data_stream_options(template, &templates).and_then(|b| b.build());
        // isInternalName: a dot prefix (no system data stream is registered)
        let patterns = self.cluster_settings().failure_store_enabled_patterns();
        Ok(Some(crate::data_stream_options::failure_store_effectively_enabled(options.as_ref(), index, index.starts_with('.'), &patterns)))
    }

    /// MetadataCreateDataStreamService.createDataStream; with
    /// `initialize_failure_store` (a document headed for the failure store
    /// creates the data stream) the failure store gets its first index,
    /// `.fs-<name>-<day>-000001`, too. Elasticsearch creates the failure
    /// index first, in the same cluster state update; here the backing
    /// index creates the data stream and the failure index follows in a
    /// second publication, to the same data stream.
    fn create_data_stream_locked(
        &self,
        gateway: std::sync::MutexGuard<'_, crate::gateway::GatewayState>,
        name: &str,
        initialize_failure_store: bool,
        validate_filter: &crate::indices::FilterValidator,
        resolve_alias_name: &dyn Fn(&str) -> Result<String, EsException>,
    ) -> Result<(), EsException> {
        let streams = gateway.data_streams().map_err(|e| EsException::internal(e.to_string()))?;
        check_new_data_stream_name(name, &streams)?;
        // the template is looked up again with the backing index's creation;
        // here it decides the failures before a name is taken
        let templates = gateway.templates();
        lookup_template_for_data_stream(&templates, name)?;
        let start_time = crate::shard::now_millis() as i64;
        let backing = default_backing_index_name(name, 1, start_time);
        let mut settings = std::collections::BTreeMap::new();
        settings.insert(crate::settings::INDEX_HIDDEN.to_string(), crate::settings::SettingRaw::Str("true".into()));
        let req = crate::indices::CreateIndexRequest {
            name: backing.clone(),
            settings,
            data_stream: Some(name.to_string()),
            ..Default::default()
        };
        match self.create_index_locked(gateway, &req, validate_filter, resolve_alias_name, None, None) {
            Ok(_) if initialize_failure_store => {
                let failure_index = default_failure_store_name(name, 1, start_time);
                let req = crate::indices::CreateIndexRequest {
                    name: failure_index,
                    settings: failure_store_index_settings(),
                    data_stream: Some(name.to_string()),
                    data_stream_generation: Some(1),
                    failure_index: true,
                    ..Default::default()
                };
                self.create_index_locked(self.gateway.lock().unwrap(), &req, validate_filter, resolve_alias_name, None, None).map(|_| ())
            }
            Ok(_) => Ok(()),
            // createBackingIndex: rethrown so that a bulk request does not
            // take it for an index another request created
            Err(e) if e.error_type == "resource_already_exists_exception" => Err(EsException {
                caused_by: Some(Box::new(e)),
                ..EsException::new(
                    "status_exception",
                    format!("data stream could not be created because backing index [{backing}] already exists"),
                    400,
                )
            }),
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backing_index_names_carry_the_day_and_generation() {
        // 2026-12-25T10:00:00Z
        assert_eq!(default_backing_index_name("logs-a", 1, 1_798_192_800_000), ".ds-logs-a-2026.12.25-000001");
        assert_eq!(default_backing_index_name("x", 1234567, 0), ".ds-x-1970.01.01-1234567");
    }

    #[test]
    fn data_stream_names_are_checked_in_order() {
        let none = crate::gateway::DataStreams::default();
        let e = |n: &str| check_new_data_stream_name(n, &none).unwrap_err().reason;
        assert_eq!(e("Logs"), "data_stream [Logs] must be lowercase");
        assert_eq!(e(".ds-x"), "data_stream [.ds-x] must not start with '.ds-'");
        assert_eq!(e(".fs-x"), "data_stream [.fs-x] must not start with '.fs-'");
        assert!(e("a,b").starts_with("data_stream [a,b] must not contain the following characters"));
        assert!(check_new_data_stream_name("logs-a", &none).is_ok());
    }

    #[test]
    fn marking_and_rolling_over_flip_rollover_on_write_in_place() {
        let ds = SmileValue::Object(vec![
            ("name".into(), SmileValue::String("d".into())),
            ("indices".into(), SmileValue::Array(vec![])),
            ("generation".into(), SmileValue::Long(1)),
            ("rollover_on_write".into(), SmileValue::Bool(false)),
            ("settings".into(), SmileValue::Object(vec![])),
        ]);
        let marked = with_rollover_on_write(&ds);
        let keys = |v: &SmileValue| match v {
            SmileValue::Object(f) => f.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>(),
            _ => panic!("not an object"),
        };
        assert_eq!(keys(&marked), keys(&ds));
        assert_eq!(marked.get("rollover_on_write"), Some(&SmileValue::Bool(true)));
        let rolled = rolled_over_data_stream(&marked, (".ds-d-2", "u"), 2, None);
        assert_eq!(rolled.get("rollover_on_write"), Some(&SmileValue::Bool(false)));
        assert_eq!(rolled.get("generation"), Some(&SmileValue::Long(2)));
    }

    #[test]
    fn a_past_backing_index_comes_first() {
        let entry = |n: &str| SmileValue::Object(vec![("index_name".into(), SmileValue::String(n.into())), ("index_uuid".into(), SmileValue::String("u".into()))]);
        let ds = SmileValue::Object(vec![
            ("name".into(), SmileValue::String("d".into())),
            ("indices".into(), SmileValue::Array(vec![entry(".ds-d-1")])),
            ("generation".into(), SmileValue::Long(1)),
            ("rollover_on_write".into(), SmileValue::Bool(true)),
        ]);
        let past = with_past_backing_index(&ds, (".ds-d-2", "u"), 2);
        assert_eq!(past.get("indices"), Some(&SmileValue::Array(vec![entry(".ds-d-2"), entry(".ds-d-1")])));
        assert_eq!(past.get("generation"), Some(&SmileValue::Long(2)));
        assert_eq!(past.get("rollover_on_write"), Some(&SmileValue::Bool(true)));
    }

    #[test]
    fn a_failure_store_rollover_appends_after_allow_custom_routing() {
        let ds = SmileValue::Object(vec![
            ("name".into(), SmileValue::String("d".into())),
            ("generation".into(), SmileValue::Long(1)),
            ("allow_custom_routing".into(), SmileValue::Bool(false)),
            ("failure_rollover_on_write".into(), SmileValue::Bool(false)),
            ("rollover_on_write".into(), SmileValue::Bool(false)),
        ]);
        let keys = |v: &SmileValue| match v {
            SmileValue::Object(f) => f.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>(),
            _ => panic!("not an object"),
        };
        let marked = with_failure_rollover_on_write(&ds);
        assert_eq!(marked.get("failure_rollover_on_write"), Some(&SmileValue::Bool(true)));
        let first = rolled_over_failure_store(&marked, (".fs-d-2", "u2"), 2);
        assert_eq!(
            keys(&first),
            ["name", "generation", "allow_custom_routing", "failure_indices", "failure_rollover_on_write", "rollover_on_write"]
        );
        assert_eq!(first.get("failure_rollover_on_write"), Some(&SmileValue::Bool(false)));
        assert_eq!(first.get("generation"), Some(&SmileValue::Long(2)));
        let second = rolled_over_failure_store(&first, (".fs-d-3", "u3"), 3);
        assert_eq!(keys(&second), keys(&first));
        match second.get("failure_indices") {
            Some(SmileValue::Array(list)) => assert_eq!(list.len(), 2),
            other => panic!("{other:?}"),
        }
        assert_eq!(default_failure_store_name("logs-a", 2, 1_798_192_800_000), ".fs-logs-a-2026.12.25-000002");
        assert!(failure_store_setting_supported("index.routing.allocation.require.zone"));
        assert!(!failure_store_setting_supported("index.codec"));
    }

    #[test]
    fn indices_added_and_removed_bump_the_generation() {
        let entry = |n: &str| {
            SmileValue::Object(vec![
                ("index_name".into(), SmileValue::String(n.into())),
                ("index_uuid".into(), SmileValue::String("u".into())),
            ])
        };
        let ds = SmileValue::Object(vec![
            ("name".into(), SmileValue::String("d".into())),
            ("indices".into(), SmileValue::Array(vec![entry(".ds-d-1"), entry(".ds-d-2")])),
            ("generation".into(), SmileValue::Int(2)),
            ("allow_custom_routing".into(), SmileValue::Bool(false)),
            ("failure_rollover_on_write".into(), SmileValue::Bool(false)),
        ]);
        let keys = |v: &SmileValue| match v {
            SmileValue::Object(f) => f.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>(),
            _ => panic!("not an object"),
        };
        // an added backing index goes first
        let added = with_index_added(&ds, ("other", "u"), false);
        assert_eq!(stored_index_names(&added, false), ["other", ".ds-d-1", ".ds-d-2"]);
        assert_eq!(added.get("generation"), Some(&SmileValue::Long(3)));
        let removed = without_index(&added, ".ds-d-1", false);
        assert_eq!(stored_index_names(&removed, false), ["other", ".ds-d-2"]);
        assert_eq!(removed.get("generation"), Some(&SmileValue::Long(4)));
        // the first failure index makes the list, after allow_custom_routing
        let failed = with_index_added(&ds, ("f1", "u"), true);
        assert_eq!(keys(&failed), ["name", "indices", "generation", "allow_custom_routing", "failure_indices", "failure_rollover_on_write"]);
        // removing the failure store's write index marks it rollover_on_write
        // and an empty list is not written
        let emptied = without_index(&failed, "f1", true);
        assert_eq!(keys(&emptied), keys(&ds));
        assert_eq!(emptied.get("failure_rollover_on_write"), Some(&SmileValue::Bool(true)));
        assert_eq!(emptied.get("generation"), Some(&SmileValue::Long(4)));
    }

    #[test]
    fn a_new_data_stream_goes_in_by_name() {
        let entry = |n: &str| SmileValue::String(n.into());
        let custom = with_data_stream(None, "b", entry("b"));
        let custom = with_data_stream(Some(&custom), "a", entry("a"));
        let custom = with_data_stream(Some(&custom), "c", entry("c"));
        let names: Vec<&str> = match custom.get(DATA_STREAM_CUSTOM) {
            Some(SmileValue::Object(f)) => f.iter().map(|(k, _)| k.as_str()).collect(),
            _ => panic!("no data streams"),
        };
        assert_eq!(names, ["a", "b", "c"]);
        assert!(custom.get(DATA_STREAM_ALIASES).is_some());
        // removing keeps the others in place
        let removed = without_data_streams(Some(&custom), &["b".to_string()]).unwrap();
        let names: Vec<&str> = match removed.get(DATA_STREAM_CUSTOM) {
            Some(SmileValue::Object(f)) => f.iter().map(|(k, _)| k.as_str()).collect(),
            _ => panic!("no data streams"),
        };
        assert_eq!(names, ["a", "c"]);
        // an alias pointing to it alone goes with it; one pointing to
        // others too loses it
        let with_alias = SmileValue::Object(vec![
            (DATA_STREAM_CUSTOM.into(), SmileValue::Object(vec![("a".into(), entry("a")), ("b".into(), entry("b"))])),
            (
                DATA_STREAM_ALIASES.into(),
                SmileValue::Object(vec![
                    (
                        "al".into(),
                        SmileValue::Object(vec![("data_streams".into(), SmileValue::Array(vec![SmileValue::String("a".into())]))]),
                    ),
                    (
                        "both".into(),
                        SmileValue::Object(vec![
                            (
                                "data_streams".into(),
                                SmileValue::Array(vec![SmileValue::String("a".into()), SmileValue::String("b".into())]),
                            ),
                            ("write_data_stream".into(), SmileValue::String("a".into())),
                        ]),
                    ),
                ]),
            ),
        ]);
        let removed = without_data_streams(Some(&with_alias), &["a".to_string()]).unwrap();
        let aliases = stored_aliases(Some(&removed)).unwrap();
        assert_eq!(aliases.len(), 1);
        assert_eq!(aliases[0].name, "both");
        assert_eq!(aliases[0].data_streams, ["b"]);
        assert_eq!(aliases[0].write_data_stream, None);
    }

    #[test]
    fn data_stream_aliases_update_as_elasticsearch_updates_them() {
        let f = br#"{"term":{"env":"production"}}"#;
        let new = alias_with(None, "al", "a", Some(true), Some(f)).unwrap();
        assert_eq!(new.data_streams, ["a"]);
        assert_eq!(new.write_data_stream.as_deref(), Some("a"));
        assert_eq!(new.filter("a"), Some(&f[..]));
        // the same again (the filter written otherwise) changes nothing
        assert_eq!(alias_with(Some(&new), "al", "a", Some(true), Some(br#"{ "term" : {"env":"production"}}"#)), None);
        assert_eq!(alias_with(Some(&new), "al", "a", None, None), None);
        // write_data_stream false clears it only for that data stream
        let b = alias_with(Some(&new), "al", "b", Some(false), None).unwrap();
        assert_eq!(b.data_streams, ["a", "b"]);
        assert_eq!(b.write_data_stream.as_deref(), Some("a"));
        let cleared = alias_with(Some(&b), "al", "a", Some(false), None).unwrap();
        assert_eq!(cleared.write_data_stream, None);
        assert_eq!(cleared.filter("a"), Some(&f[..]));
        // removing the data stream drops its filter
        let AliasRemoval::Updated(without) = alias_without(&b, "a") else { panic!("updated") };
        assert_eq!(without.data_streams, ["b"]);
        assert_eq!(without.filters, Vec::<(String, Vec<u8>)>::new());
        assert_eq!(alias_without(&without, "a"), AliasRemoval::Unchanged);
        assert_eq!(alias_without(&without, "b"), AliasRemoval::Deleted);
        // written back with the filters compressed, read back the same
        let custom = with_data_stream_aliases(None, &[b.clone()]);
        assert_eq!(stored_aliases(Some(&custom)).unwrap(), [b]);
    }
}
