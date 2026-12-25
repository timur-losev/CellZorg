// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   cluster/metadata/MetadataCreateDataStreamService.java (createDataStream,
//     createBackingIndex, lookupTemplateForDataStream, resolveDataStreamLifecycle,
//     resolveDataStreamOptions)
//   cluster/metadata/DataStream.java (the constructor's defaults, toXContent,
//     getDefaultBackingIndexName)
//   cluster/metadata/DataStreamMetadata.java (toXContentChunked)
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
use crate::gateway::GatewayState;
use crate::index_templates::{
    find_v2_template, resolve_data_stream_options, resolve_lifecycle, resolve_settings, ComposableIndexTemplate, Templates,
};
use crate::templates::setting_value_text;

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
/// removed, the rest unchanged. A data stream alias pointing to one of them
/// is refused (feature_not_supported).
pub(crate) fn without_data_streams(custom: Option<&SmileValue>, names: &[String]) -> Result<SmileValue, EsException> {
    let Some(SmileValue::Object(fields)) = custom else {
        return Ok(SmileValue::Object(Vec::new()));
    };
    if let Some(SmileValue::Object(aliases)) = custom.and_then(|c| c.get(DATA_STREAM_ALIASES)) {
        for (alias, a) in aliases {
            let points = match a.get("data_streams") {
                Some(SmileValue::Array(list)) => list.iter().any(|v| matches!(v, SmileValue::String(s) if names.contains(s))),
                _ => false,
            };
            let filtered = match a.get("filters") {
                Some(SmileValue::Object(f)) => f.iter().any(|(k, _)| names.contains(k)),
                _ => false,
            };
            if points || filtered {
                return Err(EsException::not_supported(format!(
                    "deleting a data stream that data stream alias [{alias}] points to is not supported yet"
                )));
            }
        }
    }
    let mut fields = fields.clone();
    for (k, v) in fields.iter_mut() {
        if k == DATA_STREAM_CUSTOM {
            if let SmileValue::Object(streams) = v {
                streams.retain(|(n, _)| !names.contains(n));
            }
        }
    }
    Ok(SmileValue::Object(fields))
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
    /// loses its own for none, in one published cluster state. No warning
    /// is added: the failures global retention here is the default
    /// failures retention alone, which never warns.
    pub fn set_data_stream_options(&self, names: &[String], failure_store: Option<&crate::data_stream_options::FailureStore>) -> Result<(), EsException> {
        let mut gateway = self.gateway.lock().unwrap();
        let before = gateway.project().and_then(|p| p.get(DATA_STREAM_CUSTOM)).cloned();
        let mut custom = before.clone();
        for name in names {
            let Some(ds) = custom.as_ref().and_then(|c| c.get(DATA_STREAM_CUSTOM)).and_then(|d| d.get(name)) else {
                return Err(EsException::illegal_argument(format!("data stream [{name}] not found")));
            };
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
        let (_, template) = lookup_template_for_data_stream(&templates, name)?;
        // createDataStream: the template's aliases become data stream aliases
        if crate::index_templates::resolve_aliases(&template, &templates)?.iter().any(|m| !m.is_empty()) {
            return Err(EsException::not_supported(format!(
                "creating data stream [{name}], whose template defines aliases (data stream aliases), is not supported yet"
            )));
        }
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
        // an alias pointing to one is refused
        let with_alias = SmileValue::Object(vec![
            (DATA_STREAM_CUSTOM.into(), SmileValue::Object(vec![("a".into(), entry("a"))])),
            (
                DATA_STREAM_ALIASES.into(),
                SmileValue::Object(vec![(
                    "al".into(),
                    SmileValue::Object(vec![("data_streams".into(), SmileValue::Array(vec![SmileValue::String("a".into())]))]),
                )]),
            ),
        ]);
        let e = without_data_streams(Some(&with_alias), &["a".to_string()]).unwrap_err();
        assert_eq!(e.reason, "deleting a data stream that data stream alias [al] points to is not supported yet");
    }
}
