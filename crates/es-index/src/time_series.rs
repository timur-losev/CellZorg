// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/IndexMode.java (TIME_SERIES: validateWithOtherSettings,
//     validateMapping, validateTemporalityField, validateAlias, getDefaultMapping, createDefaultMapping,
//     validateSourceFieldMapper, defaultSourceMode; STANDARD.validateRoutingPathSettings; tsdbMode;
//     LOGSDB.validateWithOtherSettings, validateSourceFieldMapper; VECTORDB_COLUMNAR.validateWithOtherSettings)
//   server/src/main/java/org/elasticsearch/index/IndexSettings.java (TIME_SERIES_START_TIME,
//     TIME_SERIES_END_TIME and its validator, SYNTHETIC_ID's validator, isValidCodecForSyntheticId,
//     TIME_SERIES_TEMPORALITY_FIELD; the end time's update consumer)
//   server/src/main/java/org/elasticsearch/index/TimestampBounds.java (updateEndTime)
//   server/src/main/java/org/elasticsearch/common/settings/Setting.java (dateSetting, get's wrapping)
//   server/src/main/java/org/elasticsearch/common/time/DateUtils.java (MAX_MILLIS_BEFORE_9999,
//     MAX_MILLIS_BEFORE_MINUS_9999)
//   server/src/main/java/org/elasticsearch/index/IndexSortConfig.java (TIME_SERIES_SORT, the defaults
//     of index.sort.* when index.sort.field is given)
//   server/src/main/java/org/elasticsearch/index/mapper/DataStreamTimestampFieldMapper.java (doValidate)
//   server/src/main/java/org/elasticsearch/cluster/metadata/MetadataCreateDataStreamService.java
//     (validateTimestampFieldMapping)
//   server/src/main/java/org/elasticsearch/index/mapper/SourceFieldMapper.java (Builder.build checks)
//   server/src/main/java/org/elasticsearch/index/mapper/DocumentMapper.java (validate: routing paths)
//   server/src/main/java/org/elasticsearch/index/mapper/MappedFieldType.java (validateMatchedRoutingPath)
//   server/src/main/java/org/elasticsearch/index/mapper/FieldTypeLookup.java (getMatchingFieldNames; the runtime field types shadow the mapped ones)
//   server/src/main/java/org/elasticsearch/cluster/routing/IndexRouting.java (ExtractFromSource errors)
//
// The time_series index mode up to its documents: the settings it takes
// and checks, the default mapping its mappings are merged over, the checks
// its mapping goes through, and the errors Elasticsearch gives operations a
// time_series index refuses. Its documents are routed by their dimensions
// (es-rest, IndexRouting) and named by the _id their parse derives
// (es-data).

use std::collections::BTreeMap;

use es_data::date::default_formatter;
use es_data::mapping::{Mapping, SourceMode, SourceParams};

use crate::errors::EsException;
use crate::index_sort::{RawSetting, INDEX_SORT_FIELD, INDEX_SORT_MISSING, INDEX_SORT_MODE, INDEX_SORT_ORDER};
use crate::settings::{IndexMode, SettingRaw};

pub const INDEX_TIME_SERIES_START_TIME: &str = "index.time_series.start_time";
pub const INDEX_TIME_SERIES_END_TIME: &str = "index.time_series.end_time";
pub const INDEX_TIME_SERIES_TEMPORALITY_FIELD: &str = "index.time_series.temporality_field";
pub const INDEX_MAPPING_SYNTHETIC_ID: &str = "index.mapping.synthetic_id";
pub const INDEX_ROUTING_PARTITION_SIZE: &str = "index.routing_partition_size";
/// The settings of this module an index takes at creation.
pub const SETTINGS: [&str; 5] = [
    INDEX_TIME_SERIES_START_TIME,
    INDEX_TIME_SERIES_END_TIME,
    INDEX_TIME_SERIES_TEMPORALITY_FIELD,
    INDEX_MAPPING_SYNTHETIC_ID,
    INDEX_ROUTING_PARTITION_SIZE,
];

/// DateUtils.MAX_MILLIS_BEFORE_MINUS_9999: the start time's default
/// (-9999-01-01T00:00:00Z).
pub const DEFAULT_START_TIME_MS: i64 = -377_705_116_800_000;
/// DateUtils.MAX_MILLIS_BEFORE_9999: the end time's default
/// (9999-12-31T23:59:59.999Z).
pub const DEFAULT_END_TIME_MS: i64 = 253_402_300_799_999;

/// IndexMode.tsdbMode
const TSDB_MODE: &str = "[index.mode=time_series]";

/// A chain of (type, reason) as an exception and its causes.
pub fn exception_chain(chain: &[(&str, String)]) -> EsException {
    let mut it = chain.iter().rev();
    let (t, r) = it.next().expect("a chain has an exception");
    let mut e = EsException::java(t, r.clone());
    for (t, r) in it {
        e = EsException::java(t, r.clone()).with_cause(e);
    }
    e
}

/// Setting.dateSetting's parser for `key`, through Setting.get: the
/// default's own text (Instant.toString) reads as the default; anything
/// else is DateFieldMapper.DEFAULT_DATE_TIME_FORMATTER.parse then
/// Instant.from. Milliseconds since the epoch (Instant.toEpochMilli). The
/// formatter's IllegalArgumentExceptions pass as they are; the
/// DateTimeException of Instant.from is wrapped as Setting.get wraps it.
pub fn parse_date_setting(key: &str, text: &str) -> Result<i64, EsException> {
    let default_ms = if key == INDEX_TIME_SERIES_START_TIME { DEFAULT_START_TIME_MS } else { DEFAULT_END_TIME_MS };
    if text == instant_text(default_ms) {
        return Ok(default_ms);
    }
    let accessor = default_formatter().parse(text).map_err(|e| {
        let chain = e.chain();
        if chain.is_empty() {
            EsException::not_supported(format!("{} (setting [{key}])", e.message()))
        } else {
            exception_chain(&chain)
        }
    })?;
    match accessor.to_instant() {
        Some(Ok((seconds, nanos))) => Ok(seconds * 1_000 + nanos / 1_000_000),
        Some(Err(chain)) => {
            Err(EsException::illegal_argument(format!("Failed to parse value [{text}] for setting [{key}]")).with_cause(exception_chain(&chain)))
        }
        None => Err(EsException::not_supported(format!("the value [{text}] of setting [{key}] is not supported yet"))),
    }
}

/// Instant.toString of an instant in milliseconds.
pub fn instant_text(ms: i64) -> String {
    es_data::date::instant_string(ms.div_euclid(1_000), ms.rem_euclid(1_000) * 1_000_000)
}

/// The start or end time `key` of settings (its default when absent).
pub fn date_setting(key: &str, get: &dyn Fn(&str) -> Option<String>) -> Result<i64, EsException> {
    match get(key) {
        Some(text) => parse_date_setting(key, &text),
        None => Ok(if key == INDEX_TIME_SERIES_START_TIME { DEFAULT_START_TIME_MS } else { DEFAULT_END_TIME_MS }),
    }
}

/// TIME_SERIES_END_TIME's validator, which reads the start time.
pub fn validate_end_time(end_ms: i64, get: &dyn Fn(&str) -> Option<String>) -> Result<(), EsException> {
    let start = date_setting(INDEX_TIME_SERIES_START_TIME, get)?;
    if start > end_ms {
        return Err(EsException::illegal_argument("index.time_series.end_time must be larger than index.time_series.start_time"));
    }
    Ok(())
}

/// TimestampBounds.updateEndTime, as a time_series index's settings take a
/// new end time: it may not move back.
pub fn update_end_time(current_end_ms: i64, new_end_ms: i64) -> Result<(), EsException> {
    if current_end_ms > new_end_ms {
        return Err(EsException::illegal_argument(format!(
            "index.time_series.end_time must be larger than current value [{current_end_ms}] but was [{}]",
            instant_text(new_end_ms)
        )));
    }
    Ok(())
}

/// SYNTHETIC_ID's validator when the setting is true: a time_series index
/// whose codec (as given) is default or best_compression.
pub fn validate_synthetic_id(mode: IndexMode, codec: &str) -> Result<(), EsException> {
    if mode != IndexMode::TimeSeries {
        return Err(EsException::illegal_argument(format!(
            "The setting [{INDEX_MAPPING_SYNTHETIC_ID}] is only permitted when [index.mode] is set to [TIME_SERIES]. Current mode: [{}].",
            mode.name().to_uppercase()
        )));
    }
    if !codec.eq_ignore_ascii_case("default") && !codec.eq_ignore_ascii_case("best_compression") {
        return Err(EsException::illegal_argument(format!(
            "The setting [{INDEX_MAPPING_SYNTHETIC_ID}] is only permitted when [index.codec] is set to [default] or [best_compression]. Current mode: [{codec}]."
        )));
    }
    Ok(())
}

/// Settings.getAsList of index.routing_path (stringListSetting): the
/// patterns, none when absent.
pub fn routing_paths(raw: Option<&SettingRaw>) -> Vec<String> {
    match raw {
        Some(SettingRaw::List(l)) => l.clone(),
        Some(SettingRaw::Str(s)) => crate::index_sort::get_as_list(Some(RawSetting::Str(s))).unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// The time_series index sort (IndexSortConfigDefaults.TIME_SERIES_SORT).
const SORT_FIELDS: [&str; 2] = ["_tsid", "@timestamp"];

/// IndexMode.TIME_SERIES.validateWithOtherSettings over the index sort
/// settings (TIME_SERIES_UNSUPPORTED, in order): each setting's value read
/// from the settings must equal its default for a time_series index. A
/// given index.sort.field gives the others the defaults of a plain sort
/// (ascending, min unless the order given is desc, missing last). The
/// settings parsed already (validate_sort_setting).
fn sort_conflict<'a>(get: &dyn Fn(&str) -> Option<RawSetting<'a>>) -> Option<&'static str> {
    let list = |key: &str| crate::index_sort::get_as_list(get(key));
    let fields = list(INDEX_SORT_FIELD);
    if let Some(f) = &fields {
        if f.iter().map(String::as_str).ne(SORT_FIELDS) {
            return Some(INDEX_SORT_FIELD);
        }
    }
    let n = fields.as_ref().map(Vec::len);
    let given_orders = list(INDEX_SORT_ORDER);
    // SortOrder.fromString: true = desc
    let orders: Vec<bool> = match (&given_orders, n) {
        (Some(o), _) => o.iter().map(|v| v.eq_ignore_ascii_case("desc")).collect(),
        (None, Some(n)) => vec![false; n],
        (None, None) => vec![false, true],
    };
    if orders != [false, true] {
        return Some(INDEX_SORT_ORDER);
    }
    // MultiValueMode: true = MAX
    let modes: Vec<bool> = match (list(INDEX_SORT_MODE), n) {
        (Some(m), _) => m.iter().map(|v| v.eq_ignore_ascii_case("max")).collect(),
        (None, Some(n)) => (0..n).map(|i| given_orders.as_ref().and_then(|o| o.get(i)).is_some_and(|o| o == "desc")).collect(),
        (None, None) => vec![false, true],
    };
    if modes != [false, true] {
        return Some(INDEX_SORT_MODE);
    }
    let missing: Vec<String> = match (list(INDEX_SORT_MISSING), n) {
        (Some(m), _) => m,
        (None, Some(n)) => vec!["_last".to_string(); n],
        (None, None) => vec!["_last".to_string(); 2],
    };
    if missing != ["_last", "_last"] {
        return Some(INDEX_SORT_MISSING);
    }
    None
}

/// IndexMode.validateWithOtherSettings of the mode given, with the
/// settings it depends on (parsed by the caller first): the time_series
/// mode's partition size, index sort and routing path; the standard
/// mode's routing path; nothing of the lookup mode's (its shard count is
/// the caller's); other modes are refused before this runs.
pub fn validate_mode_settings(mode: IndexMode, settings: &BTreeMap<String, SettingRaw>, partition_size: i64) -> Result<(), EsException> {
    let paths = routing_paths(settings.get(crate::settings::INDEX_ROUTING_PATH));
    if mode != IndexMode::TimeSeries {
        // LOGSDB: the routing path is the standard mode's rule unless the
        // index is routed on its sort fields
        let route_on_sort_fields = match settings.get(crate::settings::INDEX_LOGSDB_ROUTE_ON_SORT_FIELDS).and_then(SettingRaw::as_text) {
            Some(text) => crate::settings::parse_bool_setting(&text)?,
            None => false,
        };
        // COLUMNAR and VECTORDB_COLUMNAR validate as STANDARD,
        // LOGSDB_COLUMNAR as LOGSDB (VECTORDB_DOCUMENT checks nothing)
        let checked = matches!(mode, IndexMode::Standard | IndexMode::Columnar | IndexMode::VectordbColumnar)
            || (matches!(mode, IndexMode::Logsdb | IndexMode::LogsdbColumnar) && !route_on_sort_fields);
        // settingRequiresTimeSeries
        if checked && !paths.is_empty() {
            return Err(EsException::illegal_argument(format!("[{}] requires {TSDB_MODE}", crate::settings::INDEX_ROUTING_PATH)));
        }
        return Ok(());
    }
    let incompatible = |key: &str| EsException::illegal_argument(format!("{TSDB_MODE} is incompatible with [{key}]"));
    if partition_size != 1 {
        return Err(incompatible(INDEX_ROUTING_PARTITION_SIZE));
    }
    let get = |k: &str| settings.get(k).and_then(crate::settings::raw_setting);
    if let Some(key) = sort_conflict(&get) {
        return Err(incompatible(key));
    }
    // index.slice.enabled is never true here (its validator refuses it with
    // the slice feature flag off); index.dimensions is private: only a data stream's backing index has it, and it is not
    // named in the message
    if paths.is_empty() && routing_paths(settings.get(crate::settings::INDEX_DIMENSIONS)).is_empty() {
        return Err(EsException::illegal_argument(format!(
            "{TSDB_MODE} requires a non-empty [{}]",
            crate::settings::INDEX_ROUTING_PATH
        )));
    }
    Ok(())
}

/// IndexMode.TIME_SERIES.getDefaultMapping: the mapping a time_series
/// index's mappings are merged over (an index template merge),
/// `{"_doc": {"_data_stream_timestamp": {"enabled": true}, "properties":
/// {"@timestamp": {"type": "date"}}}}`, with the temporality field as a
/// keyword dimension when index.time_series.temporality_field names one.
pub fn default_mapping(temporality_field: Option<&str>) -> Vec<u8> {
    let mut properties = serde_json::Map::new();
    properties.insert("@timestamp".into(), serde_json::json!({"type": "date"}));
    if let Some(field) = temporality_field.filter(|f| !f.is_empty()) {
        properties.insert(field.to_string(), serde_json::json!({"type": "keyword", "time_series_dimension": true}));
    }
    let doc = serde_json::json!({"_doc": {"_data_stream_timestamp": {"enabled": true}, "properties": properties}});
    serde_json::to_vec(&doc).expect("a JSON value always serializes")
}

/// MapperService.parseMapping's wrapping of an IllegalArgumentException
/// thrown while a mapping is parsed and built.
fn failed_to_parse(message: &str) -> EsException {
    EsException::new("mapper_parsing_exception", format!("Failed to parse mapping: {message}"), 400)
        .with_cause(EsException::illegal_argument(message))
}

/// SourceFieldMapper.Builder.build given the index (its mode and the
/// source mode the index settings resolve to): filtering a synthetic
/// source, and a disabled source in a time_series or logsdb index
/// (validateSourceFieldMapper), fail.
pub fn check_source_params(params: Option<&SourceParams>, mode: IndexMode, source_mode: SourceMode) -> Result<(), EsException> {
    let default = SourceParams::default();
    let p = params.unwrap_or(&default);
    if source_mode == SourceMode::Synthetic && (!p.includes.is_empty() || !p.excludes.is_empty()) {
        return Err(failed_to_parse("filtering the stored _source is incompatible with synthetic source"));
    }
    // the mapper built: DISABLED when the setting says so, else enabled
    // unless `enabled: false` is given
    let enabled = source_mode != SourceMode::Disabled && p.enabled != Some(false);
    if (matches!(mode, IndexMode::TimeSeries | IndexMode::Logsdb) || mode.is_strict_columnar()) && !enabled {
        return Err(failed_to_parse(&format!("_source can not be disabled in index using [{}] index mode", mode.name())));
    }
    // a mapper other than the default one decides whether the source is
    // stored by its `enabled` whatever the mode, and filters what a
    // columnar source writes
    if !p.is_default() && source_mode.rebuilt() {
        return Err(EsException::not_supported(format!(
            "metadata field [_source] with [enabled: false], [includes] or [excludes] in an index whose source mode is [{}] is not supported yet",
            source_mode.name().to_lowercase()
        )));
    }
    Ok(())
}

/// DataStreamTimestampFieldMapper.doValidate when enabled: @timestamp must
/// be a date or date_nanos field, indexed, with doc values, without
/// null_value or ignore_malformed or any configured parameter beyond
/// type, meta, format and locale.
pub fn validate_timestamp_field(mapping: &Mapping) -> Result<(), EsException> {
    if !mapping.metadata.data_stream_timestamp_enabled() {
        return Ok(());
    }
    let iae = |m: String| EsException::illegal_argument(m);
    let Some(field) = mapping.lookup("@timestamp") else {
        return Err(iae("data stream timestamp field [@timestamp] does not exist".into()));
    };
    let type_name = field.kind.type_name();
    if type_name != "date" && type_name != "date_nanos" {
        return Err(iae(format!(
            "data stream timestamp field [@timestamp] is of type [{type_name}], but [date,date_nanos] is expected"
        )));
    }
    // the field's mapping as toXContent writes it (its configured
    // parameters); @timestamp has no dots, so it sits at the root
    let source = es_data::mapping_source::mapping_source(mapping);
    let mut configured = source["_doc"]["properties"]["@timestamp"].as_object().cloned().unwrap_or_default();
    for key in ["type", "meta", "format", "locale"] {
        configured.remove(key);
    }
    if configured.remove("index") == Some(serde_json::Value::Bool(false)) {
        return Err(iae("data stream timestamp field [@timestamp] indexing can't be explicitly disabled".into()));
    }
    if !field.doc_values {
        return Err(iae("data stream timestamp field [@timestamp] doesn't have doc values".into()));
    }
    if configured.contains_key("null_value") {
        return Err(iae("data stream timestamp field [@timestamp] has disallowed [null_value] attribute specified".into()));
    }
    if configured.get("ignore_malformed") == Some(&serde_json::Value::Bool(true)) {
        return Err(iae("data stream timestamp field [@timestamp] has disallowed [ignore_malformed] attribute specified".into()));
    }
    configured.remove("ignore_malformed");
    if !configured.is_empty() {
        // XContentHelper.convertToMap(ordered: false): a HashMap's key set
        let keys: Vec<&str> = configured.keys().map(String::as_str).collect();
        let order = core_codec_lucene::java_hash::hash_map_order(&keys);
        let listed: Vec<&str> = order.into_iter().map(|i| keys[i]).collect();
        return Err(iae(format!("data stream timestamp field [@timestamp] has disallowed attributes: [{}]", listed.join(", "))));
    }
    Ok(())
}

/// IndexMode.TIME_SERIES.validateMapping: no required routing, and a
/// temporality field (when the setting names one that is mapped) that is a
/// keyword dimension.
pub fn validate_mapping(mapping: &Mapping, temporality_field: Option<&str>) -> Result<(), EsException> {
    if mapping.metadata.routing_required() {
        return Err(routing_forbidden());
    }
    let Some(name) = temporality_field.filter(|f| !f.is_empty()) else {
        return Ok(());
    };
    let Some(field) = mapping.lookup(name) else {
        // a composable template is validated without the default mapping
        return Ok(());
    };
    if field.kind.type_name() != "keyword" {
        return Err(EsException::illegal_argument(format!(
            "[{INDEX_TIME_SERIES_TEMPORALITY_FIELD}] field [{name}] must be of type [keyword] but is [{}]",
            field.kind.type_name()
        )));
    }
    if !field.time_series_dimension {
        return Err(EsException::illegal_argument(format!(
            "[{INDEX_TIME_SERIES_TEMPORALITY_FIELD}] field [{name}] must be a [time_series_dimension]"
        )));
    }
    Ok(())
}

/// The metadata fields a time_series index's MappingLookup holds as field
/// mappers (the default distribution's, as a live node names them).
const METADATA_FIELD_TYPES: &[&str] = &[
    "_data_stream_timestamp", "_doc_count", "_feature", "_field_names", "_id", "_ignored", "_ignored_source", "_index",
    "_index_mode", "_nested_path", "_routing", "_seq_no", "_source", "_tier", "_ts_routing_hash", "_tsid", "_version",
];

/// The metadata fields only a time_series index has (its
/// timeSeriesIdFieldMapper and timeSeriesRoutingHashFieldMapper).
const TIME_SERIES_METADATA_FIELDS: &[&str] = &["_ts_routing_hash", "_tsid"];

/// The metadata field mappers of an index of the standard (or lookup) or
/// the time_series mode, in name order.
pub fn metadata_fields(time_series: bool) -> Vec<&'static str> {
    METADATA_FIELD_TYPES.iter().copied().filter(|n| time_series || !TIME_SERIES_METADATA_FIELDS.contains(n)).collect()
}

/// DocumentMapper.validate over index.routing_path for a time_series
/// index: every field a pattern matches (FieldTypeLookup
/// .getMatchingFieldNames: the field itself, or with a wildcard every
/// field name it matches) must be a dimension
/// (MappedFieldType.validateMatchedRoutingPath), and no pattern may name an
/// object. Elasticsearch visits the names a wildcard matches in the order
/// of an immutable map or set (Map.copyOf, Collectors.toUnmodifiableSet),
/// which a salt drawn at each JVM start decides; here they are visited in
/// name order.
pub fn validate_routing_paths(mapping: &Mapping, paths: &[String]) -> Result<(), EsException> {
    let mut fields: Vec<(&str, bool)> = mapping.field_dimensions();
    fields.extend(METADATA_FIELD_TYPES.iter().map(|n| (*n, false)));
    // the runtime field types, which shadow the mapped fields (none is a
    // dimension)
    let runtime: Vec<(String, es_data::mapping::runtime::RuntimeType)> =
        mapping.runtime.values().flat_map(|f| f.field_types()).collect();
    fields.retain(|(name, _)| !runtime.iter().any(|(r, _)| r == name));
    fields.extend(runtime.iter().map(|(r, _)| (r.as_str(), false)));
    fields.sort();
    let objects = mapping.object_paths();
    for path in paths {
        let matches: Vec<&(&str, bool)> = if path.contains('*') {
            fields.iter().filter(|(name, _)| crate::glob::glob_match(path, name)).collect()
        } else {
            fields.iter().filter(|(name, _)| name == path).collect()
        };
        if let Some((name, _)) = matches.iter().find(|(_, dimension)| !dimension) {
            // AbstractScriptFieldType.validateMatchedRoutingPath names the
            // runtime field's type
            if let Some((_, ty)) = runtime.iter().find(|(r, _)| r == name) {
                return Err(EsException::illegal_argument(format!(
                    "All fields that match routing_path must be configured with [time_series_dimension: true] or flattened fields with a list of dimensions in [time_series_dimensions] and without the [script] parameter. [{name}] was a runtime [{}].",
                    ty.name()
                )));
            }
            return Err(not_a_dimension(name));
        }
        // FieldTypeLookup.get: a name below a flattened field is its keyed
        // field type (named <root>._keyed), a dimension when the field
        // lists the key in time_series_dimensions
        if matches.is_empty() && !path.contains('*') {
            if let Some((root, key)) = mapping.flattened_child(path) {
                let es_data::mapping::LeafKind::Flattened(fl) = &root.kind else { unreachable!("a flattened root") };
                if !fl.time_series_dimensions.iter().any(|d| d == key) {
                    return Err(not_a_dimension(&format!("{}{}", root.full_path, es_data::document::FLATTENED_KEYED_SUFFIX)));
                }
            }
        }
        if objects.contains(&path.as_str()) {
            return Err(EsException::illegal_argument(format!(
                "All fields that match routing_path must be flattened fields. [{path}] was [object]."
            )));
        }
    }
    Ok(())
}

/// MappedFieldType.validateMatchedRoutingPath's refusal of a field that
/// is not a dimension.
fn not_a_dimension(name: &str) -> EsException {
    EsException::illegal_argument(format!(
        "All fields that match routing_path must be configured with [time_series_dimension: true] or flattened fields with a list of dimensions in [time_series_dimensions] and without the [script] parameter. [{name}] was not a dimension."
    ))
}

/// MetadataCreateDataStreamService.validateTimestampFieldMapping, which
/// the time_series mode applies to every index it creates: the timestamp
/// meta field must be enabled (an IllegalStateException), then validates.
pub fn validate_timestamp_mapping(mapping: &Mapping) -> Result<(), EsException> {
    if !mapping.metadata.data_stream_timestamp_enabled() {
        return Err(EsException {
            status: 500,
            ..EsException::java("illegal_state_exception", "[_data_stream_timestamp] meta field has been disabled")
        });
    }
    validate_timestamp_field(mapping)
}

/// IndexMode.TIME_SERIES.routingRequiredBad
fn routing_forbidden() -> EsException {
    EsException::illegal_argument(format!("routing is forbidden on CRUD operations that target indices in {TSDB_MODE}"))
}

/// IndexMode.validateAlias: a time_series index's aliases may not route.
pub fn validate_alias_routing(index_routing: Option<&str>, search_routing: Option<&str>) -> Result<(), EsException> {
    if index_routing.is_some() || search_routing.is_some() {
        return Err(routing_forbidden());
    }
    Ok(())
}

/// IndexRouting.ExtractFromSource.error: `operation` refused for the
/// index `index` routed from its source, in the index mode `mode`.
pub fn routing_error(index: &str, mode: &str, operation: &str) -> EsException {
    EsException::illegal_argument(format!(
        "{operation} is not supported because the destination index [{index}] is in {mode} mode"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routing_paths_reach_flattened_keys_and_runtime_fields() {
        let mapping = Mapping::parse(&serde_json::json!({
            "runtime": {"r": {"type": "long"}},
            "properties": {
                "k": {"type": "keyword", "time_series_dimension": true},
                "d": {"type": "flattened", "time_series_dimensions": ["a.b"]},
                "e": {"type": "flattened"}
            }
        }))
        .unwrap();
        let check = |p: &[&str]| {
            validate_routing_paths(&mapping, &p.iter().map(|s| s.to_string()).collect::<Vec<_>>()).map_err(|e| e.reason)
        };
        assert!(check(&["k", "d", "d.a.b", "d.*"]).is_ok());
        let tail = |s: &str| check(&[s]).unwrap_err().rsplit(" [").next().unwrap().to_string();
        assert_eq!(tail("d.a"), "d._keyed] was not a dimension.");
        assert_eq!(tail("e"), "e] was not a dimension.");
        assert_eq!(tail("e.x"), "e._keyed] was not a dimension.");
        assert_eq!(check(&["r"]).unwrap_err().rsplit("parameter. ").next().unwrap(), "[r] was a runtime [long].");
    }

    #[test]
    fn date_settings_parse_like_setting_get() {
        let p = |t: &str| parse_date_setting(INDEX_TIME_SERIES_START_TIME, t);
        assert_eq!(p("2021-04-28T00:00:00Z").unwrap(), 1_619_568_000_000);
        assert_eq!(p("1632625782000").unwrap(), 1_632_625_782_000);
        assert_eq!(p("1.5").unwrap(), 1);
        assert_eq!(p("2021-04-28T00:00:00").unwrap(), 1_619_568_000_000);
        assert_eq!(p("2021-04-28T01:00:00+01:00").unwrap(), 1_619_568_000_000);
        assert_eq!(p("-9999-01-01T00:00:00Z").unwrap(), DEFAULT_START_TIME_MS);
        assert_eq!(instant_text(DEFAULT_END_TIME_MS), "9999-12-31T23:59:59.999Z");
        assert_eq!(p("").unwrap_err().reason, "cannot parse empty datetime");
        let e = p("bogus").unwrap_err();
        assert_eq!(e.reason, "failed to parse date field [bogus] with format [strict_date_optional_time||epoch_millis]");
        assert_eq!(e.caused_by.unwrap().reason, "Failed to parse with all enclosed parsers");
        let e = p("2021-04-28").unwrap_err();
        assert_eq!(e.reason, "Failed to parse value [2021-04-28] for setting [index.time_series.start_time]");
        let cause = e.caused_by.unwrap();
        assert_eq!(
            cause.reason,
            "Unable to obtain Instant from TemporalAccessor: DateTime[years=2021, months=4, days=28, hours=null, minutes=null, seconds=null, nanos=null, zoneId=null, offset=null] of type org.elasticsearch.common.time.DateTime"
        );
        assert_eq!(cause.caused_by.unwrap().reason, "No InstantSeconds value available");
    }

    #[test]
    fn end_time_may_only_grow() {
        assert!(update_end_time(10, 10).is_ok());
        assert_eq!(
            update_end_time(1_619_654_400_000, 1_619_611_200_000).unwrap_err().reason,
            "index.time_series.end_time must be larger than current value [1619654400000] but was [2021-04-28T12:00:00Z]"
        );
    }

    #[test]
    fn sort_settings_conflict_unless_they_are_the_defaults() {
        let s = |pairs: &[(&'static str, &'static str)]| {
            let m: BTreeMap<&str, &str> = pairs.iter().copied().collect();
            sort_conflict(&|k| m.get(k).map(|v| RawSetting::Str(*v)))
        };
        assert_eq!(s(&[]), None);
        assert_eq!(s(&[(INDEX_SORT_FIELD, "a")]), Some(INDEX_SORT_FIELD));
        // the order's default follows the field given
        assert_eq!(s(&[(INDEX_SORT_FIELD, "_tsid,@timestamp")]), Some(INDEX_SORT_ORDER));
        assert_eq!(s(&[(INDEX_SORT_ORDER, "DESC")]), Some(INDEX_SORT_ORDER));
        assert_eq!(s(&[(INDEX_SORT_MODE, "MIN")]), Some(INDEX_SORT_MODE));
        assert_eq!(s(&[(INDEX_SORT_MISSING, "_last")]), Some(INDEX_SORT_MISSING));
        assert_eq!(
            s(&[
                (INDEX_SORT_FIELD, "_tsid,@timestamp"),
                (INDEX_SORT_ORDER, "asc,desc"),
                (INDEX_SORT_MODE, "min,max"),
                (INDEX_SORT_MISSING, "_last,_last")
            ]),
            None
        );
    }
}
