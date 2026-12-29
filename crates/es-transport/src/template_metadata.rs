// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   cluster/metadata/ComponentTemplateMetadata.java, ComponentTemplate.java
//   cluster/metadata/ComposableIndexTemplateMetadata.java,
//     ComposableIndexTemplate.java (and its DataStreamTemplate)
//   cluster/metadata/Template.java, ResettableValue.java
//   cluster/metadata/DataStreamLifecycle.java (Template, DownsamplingRound,
//     LifecycleType)
//   cluster/metadata/DataStreamOptions.java, DataStreamFailureStore.java
//     (their Template records)
//   action/downsample/DownsampleConfig.java (SamplingMethod)
//   common/io/stream/StreamOutput.java (writeTimeValue, writeGenericMap)
//
// The component and composable index templates of a project's metadata
// as the transport protocol carries them, over es-index's template model.
// Older peers (before the lifecycle template and the failures lifecycle)
// are refused rather than written their legacy forms.

use es_codec::index_metadata::{compress, mapping_sha256, SettingValue};
use es_codec::stream::{Generic, Result, StreamError, StreamIn, StreamOut};
use es_index::data_stream_options::{FailureStoreTemplate, OptionsTemplate};
use es_index::index_templates::{ComposableIndexTemplate, DataStreamTemplate};
use es_index::lifecycle_template::{DownsamplingRound, LifecycleTemplate, Resettable, SamplingMethod};
use es_index::rollover::TimeValue;
use es_index::templates::{ComponentTemplate, Template, TemplateSettings};
use serde_json::{Map, Value};

use crate::index_metadata::{read_alias, write_alias};
use crate::version::TransportVersion;

fn err<T>(message: impl Into<String>) -> Result<T> {
    Err(StreamError(message.into()))
}

fn supports(version: TransportVersion, name: &str) -> bool {
    version.supports(TransportVersion::from_name(name))
}

/// The forms this module writes and reads need these versions; a peer
/// older than them is refused.
fn require_modern(version: TransportVersion) -> Result<()> {
    for name in ["introduce_lifecycle_template", "introduce_failures_lifecycle", "add_sample_method_downsample_dlm"] {
        if !supports(version, name) {
            return err(format!("templates for transport version [{version}] are not supported yet"));
        }
    }
    Ok(())
}

/// TimeUnit ordinals and the nanoseconds of each
const TIME_UNIT_NANOS: [i128; 7] = [1, 1_000, 1_000_000, 1_000_000_000, 60_000_000_000, 3_600_000_000_000, 86_400_000_000_000];

/// StreamOutput.writeTimeValue: the duration, then the unit's ordinal
pub(crate) fn write_time_value(t: &TimeValue, out: &mut StreamOut) {
    let unit = TIME_UNIT_NANOS.iter().position(|n| *n == t.nanos_per_unit).expect("a TimeUnit's nanoseconds");
    out.write_zlong(t.duration);
    out.write_byte(unit as u8);
}

/// StreamInput.readTimeValue
pub(crate) fn read_time_value(input: &mut StreamIn<'_>) -> Result<TimeValue> {
    let duration = input.read_zlong()?;
    let unit = input.read_byte()? as usize;
    match TIME_UNIT_NANOS.get(unit) {
        Some(n) => Ok(TimeValue { duration, nanos_per_unit: *n }),
        None => err(format!("unknown time unit ordinal [{unit}]")),
    }
}

/// ResettableValue.write
fn write_resettable<T>(value: &Resettable<T>, out: &mut StreamOut, write: impl Fn(&T, &mut StreamOut)) {
    match value {
        Resettable::Undefined => out.write_bool(false),
        Resettable::Reset => {
            out.write_bool(true);
            out.write_bool(true);
        }
        Resettable::Value(v) => {
            out.write_bool(true);
            out.write_bool(false);
            write(v, out);
        }
    }
}

/// ResettableValue.read
fn read_resettable<T>(input: &mut StreamIn<'_>, read: impl Fn(&mut StreamIn<'_>) -> Result<T>) -> Result<Resettable<T>> {
    if !input.read_bool()? {
        return Ok(Resettable::Undefined);
    }
    if input.read_bool()? {
        return Ok(Resettable::Reset);
    }
    Ok(Resettable::Value(read(input)?))
}

/// DataStreamLifecycle.LifecycleType
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LifecycleType {
    Data,
    Failures,
}

/// DataStreamLifecycle.Template.writeTo
fn write_lifecycle(l: &LifecycleTemplate, kind: LifecycleType, out: &mut StreamOut, version: TransportVersion) {
    write_resettable(&l.data_retention, out, write_time_value);
    write_resettable(&l.downsampling, out, |rounds, out| {
        out.write_vint(rounds.len() as i32);
        for r in rounds {
            write_time_value(&r.after, out);
            // DateHistogramInterval.writeTo
            out.write_string(&r.fixed_interval);
        }
    });
    out.write_bool(l.enabled);
    out.write_vint(kind as i32);
    write_resettable(&l.downsampling_method, out, |m, out| {
        out.write_byte(match m {
            SamplingMethod::Aggregate => 0,
            SamplingMethod::LastValue => 1,
        })
    });
    // the searchable snapshots feature flag is off, as in a release build
    if supports(version, "dlm_frozen_tier_ga") {
        write_resettable(&l.frozen_after, out, write_time_value);
    }
}

/// DataStreamLifecycle.Template.read
fn read_lifecycle(input: &mut StreamIn<'_>, kind: LifecycleType, version: TransportVersion) -> Result<LifecycleTemplate> {
    let data_retention = read_resettable(input, read_time_value)?;
    let downsampling = read_resettable(input, |input| {
        let n = input.read_count()?;
        let mut rounds = Vec::with_capacity(n);
        for _ in 0..n {
            let after = read_time_value(input)?;
            let fixed_interval = input.read_string()?;
            rounds.push(DownsamplingRound::new(after, fixed_interval).map_err(|e| StreamError(e.reason.clone()))?);
        }
        Ok(rounds)
    })?;
    let enabled = input.read_bool()?;
    let read_kind = match input.read_vint()? {
        0 => LifecycleType::Data,
        1 => LifecycleType::Failures,
        other => return err(format!("unknown lifecycle type ordinal [{other}]")),
    };
    if read_kind != kind {
        return err(format!("a lifecycle of type [{read_kind:?}] where one of type [{kind:?}] belongs"));
    }
    let downsampling_method = read_resettable(input, |input| match input.read_byte()? {
        0 => Ok(SamplingMethod::Aggregate),
        1 => Ok(SamplingMethod::LastValue),
        id => err(format!("Sampling method id [{id}] is not one of the accepted ids [0, 1].")),
    })?;
    let frozen_after = if supports(version, "dlm_frozen_tier_ga") { read_resettable(input, read_time_value)? } else { Resettable::Undefined };
    Ok(LifecycleTemplate { enabled, data_retention, downsampling, downsampling_method, frozen_after })
}

/// DataStreamOptions.Template.writeTo at a version with the failures
/// lifecycle: DataStreamFailureStore.Template's enabled flag and lifecycle
fn write_options(o: &OptionsTemplate, out: &mut StreamOut, version: TransportVersion) {
    write_resettable(&o.failure_store, out, |f, out| {
        write_resettable(&f.enabled, out, |b, out| out.write_bool(*b));
        write_resettable(&f.lifecycle, out, |l, out| write_lifecycle(l, LifecycleType::Failures, out, version));
    });
}

/// DataStreamOptions.Template.read
fn read_options(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<OptionsTemplate> {
    let failure_store = read_resettable(input, |input| {
        let enabled = read_resettable(input, |i| i.read_bool())?;
        let lifecycle = read_resettable(input, |i| read_lifecycle(i, LifecycleType::Failures, version))?;
        FailureStoreTemplate::new(enabled, lifecycle).map_err(|e| StreamError(e.reason.clone()))
    })?;
    Ok(OptionsTemplate { failure_store })
}

/// Settings.writeTo of settings that may hold nulls
pub(crate) fn write_nullable_settings(settings: &TemplateSettings, out: &mut StreamOut) {
    out.write_vint(settings.len() as i32);
    for (key, value) in settings {
        out.write_string(key);
        match value {
            None => out.write_generic(&Generic::Null),
            Some(SettingValue::Str(s)) => out.write_generic(&Generic::String(s.clone())),
            Some(SettingValue::List(l)) => out.write_generic(&Generic::List(l.iter().map(|s| Generic::String(s.clone())).collect())),
        }
    }
}

/// Settings.readSettingsFromStream, nulls kept
pub(crate) fn read_nullable_settings(input: &mut StreamIn<'_>) -> Result<TemplateSettings> {
    let n = input.read_count()?;
    let mut settings = TemplateSettings::new();
    for _ in 0..n {
        let key = input.read_string()?;
        let value = match input.read_generic()? {
            Generic::Null => None,
            Generic::List(items) => Some(SettingValue::List(
                items
                    .into_iter()
                    .map(|g| match g {
                        Generic::String(s) => Ok(s),
                        other => err(format!("a list setting holding [{other:?}]")),
                    })
                    .collect::<Result<_>>()?,
            )),
            Generic::String(s) => Some(SettingValue::Str(s)),
            Generic::Int(i) => Some(SettingValue::Str(i.to_string())),
            Generic::Long(l) => Some(SettingValue::Str(l.to_string())),
            Generic::Bool(b) => Some(SettingValue::Str(b.to_string())),
            other => return err(format!("a setting value of the generic type of [{other:?}] is not supported yet")),
        };
        settings.insert(key, value);
    }
    Ok(settings)
}

/// A `_meta` map as XContentParser.map() builds it: HashMaps at every
/// level, numbers as the smallest of Integer, Long and Double
pub(crate) fn meta_generic(v: &Value) -> Generic {
    match v {
        Value::Null => Generic::Null,
        Value::Bool(b) => Generic::Bool(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) if i32::try_from(i).is_ok() => Generic::Int(i as i32),
            Some(i) => Generic::Long(i),
            None => Generic::Double(n.as_f64().unwrap_or(f64::NAN)),
        },
        Value::String(s) => Generic::String(s.clone()),
        Value::Array(a) => Generic::List(a.iter().map(meta_generic).collect()),
        Value::Object(o) => Generic::Map { linked: false, entries: o.iter().map(|(k, v)| (Generic::String(k.clone()), meta_generic(v))).collect() },
    }
}

/// A generic value read back as JSON
pub(crate) fn generic_json(g: Generic) -> Result<Value> {
    Ok(match g {
        Generic::Null => Value::Null,
        Generic::Bool(b) => Value::Bool(b),
        Generic::Int(i) => Value::from(i),
        Generic::Long(l) => Value::from(l),
        Generic::Double(d) => serde_json::Number::from_f64(d).map(Value::Number).unwrap_or(Value::Null),
        Generic::Float(f) => serde_json::Number::from_f64(f as f64).map(Value::Number).unwrap_or(Value::Null),
        Generic::String(s) | Generic::Text(s) => Value::String(s),
        Generic::List(items) | Generic::Array(items) => Value::Array(items.into_iter().map(generic_json).collect::<Result<_>>()?),
        Generic::Map { entries, .. } => {
            let mut m = Map::new();
            for (k, v) in entries {
                let Generic::String(k) = k else { return err(format!("a map key of [{k:?}]")) };
                m.insert(k, generic_json(v)?);
            }
            Value::Object(m)
        }
        other => return err(format!("a generic value of [{other:?}] in a template's metadata is not supported yet")),
    })
}

/// Template.writeTo
fn write_template(t: &Template, out: &mut StreamOut, version: TransportVersion) {
    match &t.settings {
        Some(s) => {
            out.write_bool(true);
            write_nullable_settings(s, out);
        }
        None => out.write_bool(false),
    }
    match &t.mappings {
        Some(source) => {
            out.write_bool(true);
            // CompressedXContent.writeTo
            out.write_string(&mapping_sha256(source));
            match &t.mappings_compressed {
                Some(bytes) => out.write_byte_array(bytes),
                None => out.write_byte_array(&compress(source)),
            }
        }
        None => out.write_bool(false),
    }
    match &t.aliases {
        Some(aliases) => {
            out.write_bool(true);
            out.write_vint(aliases.len() as i32);
            for (name, alias) in aliases {
                out.write_string(name);
                write_alias(name, alias, out);
            }
        }
        None => out.write_bool(false),
    }
    match &t.lifecycle {
        Some(l) => {
            out.write_bool(true);
            write_lifecycle(l, LifecycleType::Data, out, version);
        }
        None => out.write_bool(false),
    }
    write_resettable(&t.data_stream_options, out, |o, out| write_options(o, out, version));
}

/// new Template(StreamInput)
fn read_template(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<Template> {
    let settings = if input.read_bool()? { Some(read_nullable_settings(input)?) } else { None };
    let (mappings, mappings_compressed) = if input.read_bool()? {
        let _sha256 = input.read_string()?;
        let bytes = input.read_byte_array()?;
        if bytes.starts_with(es_codec::cluster_state::DEFLATE_HEADER) {
            let source = es_codec::cluster_state::uncompress(&bytes).map_err(|e| StreamError(format!("can't uncompress a compressed source: {e}")))?;
            (Some(source), Some(bytes))
        } else {
            (Some(bytes), None)
        }
    } else {
        (None, None)
    };
    let aliases = if input.read_bool()? {
        let n = input.read_count()?;
        let mut aliases = Vec::with_capacity(n);
        for _ in 0..n {
            let _key = input.read_string()?;
            aliases.push(read_alias(input)?);
        }
        Some(aliases)
    } else {
        None
    };
    let lifecycle = if input.read_bool()? { Some(read_lifecycle(input, LifecycleType::Data, version)?) } else { None };
    let data_stream_options = read_resettable(input, |i| read_options(i, version))?;
    Ok(Template { settings, mappings, mappings_compressed, aliases, lifecycle, data_stream_options })
}

/// ComponentTemplateMetadata.writeTo: the templates by name
pub fn write_component_templates(templates: &[(String, ComponentTemplate)], out: &mut StreamOut, version: TransportVersion) -> Result<()> {
    require_modern(version)?;
    out.write_vint(templates.len() as i32);
    for (name, c) in templates {
        out.write_string(name);
        write_template(&c.template, out, version);
        out.write_optional_vlong(c.version);
        match &c.meta {
            Some(meta) => {
                out.write_bool(true);
                out.write_generic(&meta_generic(meta));
            }
            None => out.write_bool(false),
        }
        out.write_optional_bool(c.deprecated);
        if supports(version, "component_template_tracking_info") {
            out.write_optional_long(c.created_date_millis);
            out.write_optional_long(c.modified_date_millis);
        }
    }
    Ok(())
}

/// new ComponentTemplateMetadata(StreamInput)
pub fn read_component_templates(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<Vec<(String, ComponentTemplate)>> {
    require_modern(version)?;
    let n = input.read_count()?;
    let mut templates = Vec::with_capacity(n);
    for _ in 0..n {
        let name = input.read_string()?;
        let template = read_template(input, version)?;
        let version_field = input.read_optional_vlong()?;
        let meta = if input.read_bool()? { Some(generic_json(input.read_generic()?)?) } else { None };
        let deprecated = input.read_optional_bool()?;
        let (created_date_millis, modified_date_millis) = if supports(version, "component_template_tracking_info") {
            (input.read_optional_long()?, input.read_optional_long()?)
        } else {
            (None, None)
        };
        templates.push((name, ComponentTemplate { template, version: version_field, meta, deprecated, created_date_millis, modified_date_millis }));
    }
    Ok(templates)
}

/// ComposableIndexTemplateMetadata.writeTo: the templates by name
pub fn write_index_templates(templates: &[(String, ComposableIndexTemplate)], out: &mut StreamOut, version: TransportVersion) -> Result<()> {
    require_modern(version)?;
    out.write_vint(templates.len() as i32);
    for (name, t) in templates {
        if let Some(u) = &t.unmodelled {
            return err(format!("index template [{name}] holds [{}], which is not supported yet", u.0));
        }
        out.write_string(name);
        out.write_string_collection(&t.index_patterns);
        match &t.template {
            Some(template) => {
                out.write_bool(true);
                write_template(template, out, version);
            }
            None => out.write_bool(false),
        }
        // the constructor turns a null list into an empty one
        out.write_optional_string_collection(Some(&t.composed_of));
        out.write_optional_vlong(t.priority);
        out.write_optional_vlong(t.version);
        out.write_generic(&t.meta.as_ref().map_or(Generic::Null, meta_generic));
        match &t.data_stream {
            Some(ds) => {
                out.write_bool(true);
                out.write_bool(ds.hidden);
                out.write_bool(ds.allow_custom_routing);
            }
            None => out.write_bool(false),
        }
        out.write_optional_bool(t.allow_auto_create);
        out.write_optional_string_collection(t.ignore_missing_component_templates.as_deref());
        out.write_optional_bool(t.deprecated);
        if supports(version, "index_template_tracking_info") {
            out.write_optional_long(t.created_date_millis);
            out.write_optional_long(t.modified_date_millis);
        }
        if supports(version, "composable_index_template_managed_field") {
            out.write_bool(t.registry_installed);
        }
    }
    Ok(())
}

/// new ComposableIndexTemplateMetadata(StreamInput)
pub fn read_index_templates(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<Vec<(String, ComposableIndexTemplate)>> {
    require_modern(version)?;
    let n = input.read_count()?;
    let mut templates = Vec::with_capacity(n);
    for _ in 0..n {
        let name = input.read_string()?;
        let index_patterns = input.read_string_collection()?;
        let template = if input.read_bool()? { Some(read_template(input, version)?) } else { None };
        let composed_of = input.read_optional_string_collection()?.unwrap_or_default();
        let priority = input.read_optional_vlong()?;
        let version_field = input.read_optional_vlong()?;
        let meta = match input.read_generic()? {
            Generic::Null => None,
            g => Some(generic_json(g)?),
        };
        let data_stream = if input.read_bool()? {
            Some(DataStreamTemplate { hidden: input.read_bool()?, allow_custom_routing: input.read_bool()? })
        } else {
            None
        };
        let allow_auto_create = input.read_optional_bool()?;
        let ignore_missing_component_templates = input.read_optional_string_collection()?;
        let deprecated = input.read_optional_bool()?;
        let (created_date_millis, modified_date_millis) = if supports(version, "index_template_tracking_info") {
            (input.read_optional_long()?, input.read_optional_long()?)
        } else {
            (None, None)
        };
        let registry_installed = supports(version, "composable_index_template_managed_field") && input.read_bool()?;
        templates.push((
            name,
            ComposableIndexTemplate {
                index_patterns,
                template,
                composed_of,
                priority,
                version: version_field,
                meta,
                data_stream,
                allow_auto_create,
                ignore_missing_component_templates,
                deprecated,
                registry_installed,
                created_date_millis,
                modified_date_millis,
                unmodelled: None,
            },
        ));
    }
    Ok(templates)
}
