// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   libs/core/src/main/java/org/elasticsearch/core/TimeValue.java (parseTimeValue, toString)
//   server/src/main/java/org/elasticsearch/common/settings/Setting.java
//     (get: "Failed to parse value", parseInt bounds, timeSetting)
//   server/src/main/java/org/elasticsearch/common/settings/Settings.java
//     (Builder.loadFromMap flattening, normalizePrefix)
//   server/src/main/java/org/elasticsearch/cluster/metadata/IndexMetadata.java
//   server/src/main/java/org/elasticsearch/cluster/metadata/DataStreamFailureStoreDefinition.java
//     (FAILURE_STORE_DEFINITION_VERSION_SETTING)
//     (number_of_shards 1..1024, number_of_replicas >= 0, number_of_routing_shards
//     and getRoutingFactor)
//   server/src/main/java/org/elasticsearch/common/settings/AbstractScopedSettings.java
//     (validate: every key, the first failure with the others suppressed)
//   server/src/main/java/org/elasticsearch/index/IndexSettings.java (refresh_interval,
//     index.mapping.source.mode, index.recovery.use_synthetic_source, USE_DOC_VALUES_SKIPPER,
//     IGNORE_ABOVE_SETTING)
//   server/src/main/java/org/elasticsearch/index/IndexVersions.java (STATELESS_SKIPPERS_ENABLED_FOR_TSDB, SEQ_NO_WITHOUT_POINTS,
//     ENABLE_IGNORE_MALFORMED_LOGSDB, ENABLE_IGNORE_ABOVE_LOGSDB, SKIPPERS_ENABLED_BY_DEFAULT_IN_LOGSDB,
//     SKIPPERS_ENABLED_BY_DEFAULT, SKIPPER_DEFAULTS_ONLY_ON_TSDB, DISABLE_NORMS_BY_DEFAULT_FOR_LOGSDB_AND_TSDB)
//   server/src/main/java/org/elasticsearch/index/mapper/Mapper.java (index.mapping.synthetic_source_keep,
//     IgnoreAbove defaults)
//   server/src/main/java/org/elasticsearch/index/mapper/FieldMapper.java (IGNORE_MALFORMED_SETTING)
//   server/src/main/java/org/elasticsearch/index/mapper/NumberFieldMapper.java (COERCE_SETTING)
//   server/src/main/java/org/elasticsearch/action/support/ActiveShardCount.java (parseString)
//   (the index.sort.* settings: index_sort.rs)
//   server/src/main/java/org/elasticsearch/cluster/metadata/AutoExpandReplicas.java (parse,
//     calculateDesiredNumberOfReplicas)
//   server/src/main/java/org/elasticsearch/cluster/routing/allocation/decider/EnableAllocationDecider.java
//     (index.routing.rebalance.enable)
//   server/src/main/java/org/elasticsearch/index/IndexMode.java (the index.mode values, LOOKUP's
//     validateWithOtherSettings and IndexModeSettingsProvider; isColumnar, isStrictColumnar,
//     isSearchOptimizedColumnar, getDefaultCodec, defaultSourceMode; VECTORDB_COLUMNAR)
//   server/src/main/java/org/elasticsearch/index/IndexSettings.java (LOGSDB_ROUTE_ON_SORT_FIELDS,
//     USE_ES_812_POSTINGS_FORMAT, USE_TIME_SERIES_DOC_VALUES_FORMAT_SETTING, useDocValuesSkipperForHostname)
//   server/src/main/java/org/elasticsearch/index/mapper/TextFieldMapper.java (the norms default),
//     DateFieldMapper.java (indexType), KeywordFieldMapper.java (shouldUseHostnameSkipper)
//   server/src/main/java/org/elasticsearch/index/IndexSettings.java (the search limits:
//     MAX_RESULT_WINDOW_SETTING .. MAX_SLICES_PER_SCROLL, MAX_NGRAM_DIFF_SETTING)
//   server/src/main/java/org/elasticsearch/index/engine/EngineConfig.java (INDEX_CODEC_SETTING)
//   server/src/main/java/org/elasticsearch/index/mapper/MapperService.java
//     (INDEX_MAPPING_TOTAL_FIELDS_LIMIT_SETTING, INDEX_MAPPING_IGNORE_DYNAMIC_BEYOND_LIMIT_SETTING)
//   server/src/main/java/org/elasticsearch/common/settings/Setting.java (parseLong)
//   server/src/main/java/org/elasticsearch/index/IndexSettings.java (DYNAMIC_STRINGS_AUTO_TEXT,
//     DYNAMIC_STRINGS_AUTO_KEYWORD_SUBFIELD)
//   server/src/main/java/org/elasticsearch/index/codec/CodecService.java (the codec names)
//   server/src/main/java/org/elasticsearch/index/IndexSettings.java (INDEX_MAPPING_EXCLUDE_SOURCE_VECTORS_SETTING)
//   modules/percolator/src/main/java/org/elasticsearch/percolator/PercolatorFieldMapper.java
//     (INDEX_MAP_UNMAPPED_FIELDS_AS_TEXT_SETTING)
//
// Setting values the way Elasticsearch reads them: request settings are
// flattened to dotted keys with string (or list) values, numbers keep their
// text, and typed reads fail with Elasticsearch's messages. Index creation
// accepts number_of_shards, number_of_replicas, number_of_routing_shards,
// refresh_interval and the settings listed above; every other index setting is an explicit
// feature_not_supported error (the x-pack setting registry cannot be read, so
// an "unknown setting" verdict could be wrong).

use std::collections::BTreeMap;

use serde_json::Value;

use es_codec::index_metadata::SettingValue;
use es_data::mapping::{SourceConfig, SourceKeepMode, SourceMode};

use crate::errors::EsException;

/// IndexMetadata.INDEX_NUMBER_OF_SHARDS_SETTING maximum (es.index.max_number_of_shards)
pub const MAX_NUMBER_OF_SHARDS: i64 = 1024;

/// java.lang.NumberFormatException.forInputString for radix 10
fn number_format(s: &str) -> EsException {
    EsException::java("number_format_exception", format!("For input string: \"{s}\""))
}

/// Long.parseLong / Integer.parseInt over ASCII digits: an optional sign,
/// then at least one digit.
fn java_parse_integer(s: &str) -> Option<i128> {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let v: i128 = digits.parse().unwrap_or(i128::MAX);
    Some(if s.starts_with('-') { -v } else { v })
}

/// Double.parseDouble on a lowercased string: optional sign, decimal
/// mantissa with at least one digit, optional exponent, optional f/d suffix.
pub fn java_parses_as_double(s: &str) -> bool {
    let s = s.trim_matches(|c: char| c <= ' ');
    let s = s.strip_prefix(['+', '-']).unwrap_or(s);
    let s = s.strip_suffix(['f', 'd']).unwrap_or(s);
    let (mantissa, exponent) = match s.split_once('e') {
        Some((m, e)) => (m, Some(e)),
        None => (s, None),
    };
    let (int, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = |p: &str| p.bytes().all(|b| b.is_ascii_digit());
    if !(digits(int) && digits(frac)) || int.len() + frac.len() == 0 {
        return false;
    }
    match exponent {
        None => true,
        Some(e) => {
            let e = e.strip_prefix(['+', '-']).unwrap_or(e);
            !e.is_empty() && digits(e)
        }
    }
}

/// A parsed TimeValue in milliseconds (TimeValue.millis(): truncating);
/// -1 is TimeValue.MINUS_ONE.
pub type TimeMillis = i64;

/// TimeValue.parseTimeValue(sValue, settingName)
pub fn parse_time_value(value: &str, setting: &str) -> Result<TimeMillis, EsException> {
    let (duration, nanos_per_unit) = parse_time_parts(value, setting)?;
    Ok((duration as i128 * nanos_per_unit / 1_000_000).clamp(i64::MIN as i128, i64::MAX as i128) as i64)
}

/// TimeValue.toString of TimeValue.parseTimeValue(sValue, settingName):
/// toHumanReadableString(1), the largest unit the value reaches with one
/// decimal at most, a negative duration as its bare number.
pub fn time_value_string(value: &str, setting: &str) -> Result<String, EsException> {
    let (duration, nanos_per_unit) = parse_time_parts(value, setting)?;
    Ok(human_readable_time(duration, nanos_per_unit))
}

/// TimeValue.toHumanReadableString(1) of `duration` units of
/// `nanos_per_unit` nanoseconds each.
pub fn human_readable_time(duration: i64, nanos_per_unit: i128) -> String {
    human_readable_time_pieces(duration, nanos_per_unit, 1)
}

/// TimeValue.toHumanReadableString(fractionPieces)
pub fn human_readable_time_pieces(duration: i64, nanos_per_unit: i128, fraction_pieces: usize) -> String {
    if duration < 0 {
        return duration.to_string();
    }
    // TimeUnit.toNanos saturates
    let nanos = (duration as i128 * nanos_per_unit).min(i64::MAX as i128) as i64;
    if nanos == 0 {
        return "0s".to_string();
    }
    const C1: i64 = 1_000;
    const C2: i64 = C1 * 1_000;
    const C3: i64 = C2 * 1_000;
    const C4: i64 = C3 * 60;
    const C5: i64 = C4 * 60;
    const C6: i64 = C5 * 24;
    let (divisor, suffix) = [(C6, "d"), (C5, "h"), (C4, "m"), (C3, "s"), (C2, "ms"), (C1, "micros")]
        .into_iter()
        .find(|(c, _)| nanos >= *c)
        .unwrap_or((1, "nanos"));
    format_decimal(nanos as f64 / divisor as f64, fraction_pieces) + suffix
}

/// TimeValue.formatDecimal: Double.toString's digits cut to
/// `fraction_pieces` decimals (trailing zeros and a zero fraction
/// dropped), an exponent kept.
fn format_decimal(value: f64, fraction_pieces: usize) -> String {
    let p = es_data::java_fmt::java_double(value);
    let ix = p.find('.').map_or(0, |i| i + 1);
    let ex = p.find('E');
    let fraction_end = ex.unwrap_or_else(|| (ix + fraction_pieces).min(p.len()));
    let fraction_value = p.get(ix..fraction_end).and_then(|f| f.parse::<i64>().ok()).unwrap_or(0);
    let tail = ex.map_or("", |e| &p[e..]);
    if fraction_value == 0 || fraction_pieces == 0 {
        return format!("{}{tail}", &p[..ix - 1]);
    }
    let fractions: String = p[ix..fraction_end].chars().take(fraction_pieces).collect();
    format!("{}{}{tail}", &p[..ix], fractions.trim_end_matches('0'))
}

/// TimeValue.parseTimeValue as its parts: the duration and the
/// nanoseconds of its unit (-1 and zero without a unit count as
/// milliseconds).
pub fn parse_time_parts(value: &str, setting: &str) -> Result<(i64, i128), EsException> {
    let normalized = value.to_lowercase();
    let normalized = normalized.trim_matches(|c: char| c <= ' ');
    let unit = |suffix: &str, nanos_per_unit: i128| -> Result<(i64, i128), EsException> {
        Ok((parse_time_number(value, normalized, suffix, setting)?, nanos_per_unit))
    };
    if normalized.ends_with("nanos") {
        unit("nanos", 1)
    } else if normalized.ends_with("micros") {
        unit("micros", 1_000)
    } else if normalized.ends_with("ms") {
        unit("ms", 1_000_000)
    } else if normalized.ends_with('s') {
        unit("s", 1_000_000_000)
    } else if value.ends_with('m') {
        // case-sensitive: 'M' would mean months
        unit("m", 60_000_000_000)
    } else if normalized.ends_with('h') {
        unit("h", 3_600_000_000_000)
    } else if normalized.ends_with('d') {
        unit("d", 86_400_000_000_000)
    } else if is_minus_one(normalized) {
        Ok((-1, 1_000_000))
    } else if !normalized.is_empty() && normalized.bytes().all(|b| b == b'0') {
        Ok((0, 1_000_000))
    } else {
        Err(EsException::illegal_argument(format!(
            "failed to parse setting [{setting}] with value [{value}] as a time value: unit is missing or unrecognized"
        )))
    }
}

/// normalized.matches("-0*1")
fn is_minus_one(s: &str) -> bool {
    s.strip_prefix('-').and_then(|r| r.strip_suffix('1')).is_some_and(|z| z.bytes().all(|b| b == b'0'))
}

/// TimeValue.parse: the number before the unit suffix.
fn parse_time_number(initial: &str, normalized: &str, suffix: &str, setting: &str) -> Result<i64, EsException> {
    let s = normalized[..normalized.len() - suffix.len()].trim_matches(|c: char| c <= ' ');
    match java_parse_integer(s) {
        Some(v) if (i64::MIN as i128..=i64::MAX as i128).contains(&v) => {
            if v < -1 {
                return Err(EsException::illegal_argument(format!(
                    "failed to parse setting [{setting}] with value [{initial}] as a time value: negative durations are not supported"
                )));
            }
            Ok(v as i64)
        }
        _ => {
            let reason = if java_parses_as_double(s) {
                format!("failed to parse [{initial}], fractional time values are not supported")
            } else {
                format!("failed to parse [{initial}]")
            };
            Err(EsException::illegal_argument(reason).with_cause(number_format(s)))
        }
    }
}

/// Setting.parseInt(s, min, max, key) behind Setting.get's
/// NumberFormatException wrapping.
pub fn parse_int_setting(s: &str, min: i64, max: i64, key: &str) -> Result<i64, EsException> {
    let bounds = |op: &str, bound: i64| {
        EsException::illegal_argument(format!("Failed to parse value [{s}] for setting [{key}] must be {op} {bound}"))
    };
    let Some(v) = java_parse_integer(s) else {
        return Err(EsException::illegal_argument(format!("Failed to parse value [{s}] for setting [{key}]"))
            .with_cause(number_format(s)));
    };
    if v < min as i128 {
        return Err(bounds(">=", min));
    }
    if v > max as i128 {
        return Err(bounds("<=", max));
    }
    Ok(v as i64)
}

/// A flattened settings value.
#[derive(Debug, Clone, PartialEq)]
pub enum SettingRaw {
    Str(String),
    List(Vec<String>),
    Null,
}

impl SettingRaw {
    /// Settings.get: a list reads as java.util.List.toString
    pub fn as_text(&self) -> Option<String> {
        match self {
            SettingRaw::Str(s) => Some(s.clone()),
            SettingRaw::List(l) => Some(format!("[{}]", l.join(", "))),
            SettingRaw::Null => None,
        }
    }
}

/// The text Jackson's parser.text() gives a scalar.
fn scalar_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

/// Settings.Builder.loadFromMap: nested objects become dotted keys.
pub fn flatten_settings(map: &serde_json::Map<String, Value>) -> Result<BTreeMap<String, SettingRaw>, EsException> {
    fn walk(prefix: &str, map: &serde_json::Map<String, Value>, out: &mut BTreeMap<String, SettingRaw>) -> Result<(), EsException> {
        for (k, v) in map {
            let key = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
            match v {
                Value::Object(o) => walk(&key, o, out)?,
                Value::Null => {
                    out.insert(key, SettingRaw::Null);
                }
                Value::Array(items) => {
                    let mut list = Vec::with_capacity(items.len());
                    for item in items {
                        match scalar_text(item) {
                            Some(t) => list.push(t),
                            None => {
                                return Err(EsException::not_supported(format!(
                                    "setting [{key}]: list elements that are not plain values are not supported yet"
                                )))
                            }
                        }
                    }
                    out.insert(key, SettingRaw::List(list));
                }
                scalar => {
                    out.insert(key, SettingRaw::Str(scalar_text(scalar).expect("scalar")));
                }
            }
        }
        Ok(())
    }
    let mut out = BTreeMap::new();
    walk("", map, &mut out)?;
    Ok(out)
}

/// Settings.Builder.normalizePrefix("index.")
pub fn normalize_index_prefix(flat: BTreeMap<String, SettingRaw>) -> BTreeMap<String, SettingRaw> {
    flat.into_iter().map(|(k, v)| if k.starts_with("index.") { (k, v) } else { (format!("index.{k}"), v) }).collect()
}

/// The index settings a create-index request may carry here.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateIndexSettings {
    /// raw text, as stored in the index metadata
    pub number_of_shards: Option<String>,
    pub number_of_replicas: Option<String>,
    pub refresh_interval: Option<String>,
    pub shards: u32,
    pub replicas: u32,
    /// None: never scheduled (-1 or 0)
    pub refresh_interval_ms: Option<u64>,
    /// an explicit index.number_of_routing_shards (not kept in the index
    /// settings: it becomes the metadata's routing_num_shards)
    pub routing_shards: Option<u32>,
    /// the index.blocks.* settings given, with their (validated) text
    pub blocks: Vec<(String, String)>,
    /// the source settings given, with their text
    pub source_settings: Vec<(String, String)>,
    /// how documents keep their source, those settings resolved
    pub source: SourceConfig,
    /// the index.sort.* settings given, as given
    pub sort_settings: Vec<(String, SettingRaw)>,
    /// the index sort those settings make (empty: none)
    pub index_sort: Vec<crate::index_sort::SortSpec>,
    /// index.auto_expand_replicas and index.routing.rebalance.enable as
    /// given, with their (validated) text
    pub allocation_settings: Vec<(String, String)>,
    /// index.auto_expand_replicas resolved (None: disabled)
    pub auto_expand: Option<AutoExpandReplicas>,
    /// index.mode as given (standard, lookup or time_series here)
    pub mode: Option<String>,
    /// index.routing_path and the time_series settings given
    /// (time_series::SETTINGS), as given
    pub mode_settings: Vec<(String, SettingRaw)>,
    /// the search limits, mapping limits, mapping parameter defaults and
    /// translog settings given (and index.soft_deletes.enabled), with
    /// their (validated) text
    pub limit_settings: Vec<(String, String)>,
    /// the codec settings given (index.codec, CODEC_FORMAT_SETTINGS),
    /// with their (validated) text
    pub codec_settings: Vec<(String, String)>,
    /// the index.analysis.* settings given, as given
    pub analysis_settings: Vec<(String, SettingRaw)>,
    /// the index allocation filters given (index.routing.allocation.
    /// require.*, include.*, exclude.*), as given
    pub filter_settings: Vec<(String, SettingRaw)>,
}

pub const INDEX_NUMBER_OF_SHARDS: &str = "index.number_of_shards";
/// IndexSettings.MAX_NGRAM_DIFF_SETTING
pub const INDEX_MAX_NGRAM_DIFF: &str = "index.max_ngram_diff";
pub const INDEX_MAX_SHINGLE_DIFF: &str = "index.max_shingle_diff";
pub const INDEX_NUMBER_OF_REPLICAS: &str = "index.number_of_replicas";
pub const INDEX_REFRESH_INTERVAL: &str = "index.refresh_interval";
pub const INDEX_NUMBER_OF_ROUTING_SHARDS: &str = "index.number_of_routing_shards";
/// IndexMetadata.APIBlock settings (boolSetting, dynamic)
pub const BLOCK_SETTINGS: [&str; 5] = [
    "index.blocks.read_only",
    "index.blocks.read",
    "index.blocks.write",
    "index.blocks.metadata",
    "index.blocks.read_only_allow_delete",
];
/// IndexSettings.INDEX_MAPPER_SOURCE_MODE_SETTING
pub const INDEX_MAPPING_SOURCE_MODE: &str = "index.mapping.source.mode";
/// Mapper.SYNTHETIC_SOURCE_KEEP_INDEX_SETTING
pub const INDEX_MAPPING_SYNTHETIC_SOURCE_KEEP: &str = "index.mapping.synthetic_source_keep";
/// IndexSettings.RECOVERY_USE_SYNTHETIC_SOURCE_SETTING
pub const INDEX_RECOVERY_USE_SYNTHETIC_SOURCE: &str = "index.recovery.use_synthetic_source";
/// IndexMetadata.SETTING_AUTO_EXPAND_REPLICAS (dynamic)
pub const INDEX_AUTO_EXPAND_REPLICAS: &str = "index.auto_expand_replicas";
/// EnableAllocationDecider.INDEX_ROUTING_REBALANCE_ENABLE_SETTING
/// (dynamic). Rebalancing moves started shards between nodes; a single
/// node never rebalances, whatever the value.
pub const INDEX_ROUTING_REBALANCE_ENABLE: &str = "index.routing.rebalance.enable";
/// EnableAllocationDecider.INDEX_ROUTING_ALLOCATION_ENABLE_SETTING
/// (dynamic): when set, it overrides `cluster.routing.allocation.enable`
/// for the index's shards.
pub const INDEX_ROUTING_ALLOCATION_ENABLE: &str = "index.routing.allocation.enable";
/// IndexMetadata.INDEX_HIDDEN_SETTING: a boolean, false by default,
/// Dynamic. A hidden index is left out of wildcard expressions unless they
/// expand hidden indices (system indices are always hidden).
pub const INDEX_HIDDEN: &str = "index.hidden";
/// IndexMetadata.INDEX_FORMAT_SETTING: an int, 0 by default, Final. A
/// managed system index records its descriptor's format in it.
pub const INDEX_FORMAT: &str = "index.format";
/// The index metadata settings above, carried into the index's settings as
/// given once they parse.
/// DataStreamFailureStoreDefinition.FAILURE_STORE_DEFINITION_VERSION_SETTING:
/// an int, 0 by default, IndexScope (neither dynamic nor final)
pub const INDEX_FAILURE_STORE_VERSION: &str = "index.failure_store.version";
pub const METADATA_SETTINGS: [&str; 3] = [INDEX_HIDDEN, INDEX_FORMAT, INDEX_FAILURE_STORE_VERSION];

/// Setting.get for a metadata setting's text: INDEX_HIDDEN_SETTING's
/// boolean, INDEX_FORMAT_SETTING's int (Setting.intSetting without bounds).
pub fn parse_metadata_setting(key: &str, text: &str) -> Result<(), EsException> {
    match key {
        INDEX_HIDDEN => parse_bool_setting(text).map(|_| ()),
        INDEX_FORMAT | INDEX_FAILURE_STORE_VERSION => parse_int_setting(text, i32::MIN as i64, i32::MAX as i64, key).map(|_| ()),
        _ => unreachable!("a metadata setting"),
    }
}
/// IndexSettings.MODE (final)
pub const INDEX_MODE: &str = "index.mode";

/// IndexMetadata.INDEX_ROUTING_PATH (final, a string list)
pub const INDEX_ROUTING_PATH: &str = "index.routing_path";

/// IndexMetadata.INDEX_DIMENSIONS (dynamic, private, a string list): the
/// dimension paths a time_series data stream's backing index builds its
/// tsid from while routing; only Elasticsearch sets it
/// (TimeSeriesIndexSettingsProvider).
pub const INDEX_DIMENSIONS: &str = "index.dimensions";

/// IndexMetadata.INDEX_DIMENSIONS_TSID_STRATEGY_ENABLED (final, boolean,
/// true by default)
pub const INDEX_DIMENSIONS_TSID_STRATEGY_ENABLED: &str = "index.dimensions_tsid_strategy_enabled";

/// MetadataCreateIndexService.validatePrivateSettingsNotExplicitlySet over
/// the private index settings this node knows: the errors for those a
/// request or template gives.
pub fn private_setting_errors<'a>(keys: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    keys.into_iter()
        .filter(|k| k.as_str() == INDEX_DIMENSIONS)
        .map(|k| format!("private index setting [{k}] can not be set explicitly"))
        .collect()
}

/// IndexSettings: the int settings that bound what a search request may
/// ask of an index (dynamic), as (key, default, minimum). The rescore
/// window falls back to the result window.
pub const SEARCH_LIMIT_SETTINGS: [(&str, i64, i64); 14] = [
    (INDEX_MAX_RESULT_WINDOW, 10_000, 1),
    ("index.max_inner_result_window", 100, 1),
    (INDEX_MAX_RESCORE_WINDOW, 10_000, 1),
    ("index.max_docvalue_fields_search", 100, 0),
    ("index.max_script_fields", 32, 0),
    ("index.max_regex_length", 1_000, 1),
    (INDEX_MAX_TERMS_COUNT, 65_536, 1),
    ("index.max_slices_per_scroll", 1_024, 1),
    // IndexSettings.MAX_TOKEN_COUNT_SETTING, MAX_ANALYZE_CHAR_COUNT_SETTING:
    // the _analyze API's limits
    (INDEX_ANALYZE_MAX_TOKEN_COUNT, 10_000, 1),
    (INDEX_ANALYZE_MAX_CHAR_COUNT, 1_000_000, 1),
    // MAX_ANALYZED_OFFSET_SETTING, MAX_NUMBER_OF_FRAGMENTS_SETTING: the
    // highlighters' limits
    (INDEX_HIGHLIGHT_MAX_ANALYZED_OFFSET, 1_000_000, 1),
    (INDEX_HIGHLIGHT_MAX_NUMBER_OF_FRAGMENTS, 10_000, 1),
    // MAX_NGRAM_DIFF_SETTING: the n-gram filters' spread of grams (read
    // when the index's analyzers are built)
    ("index.max_ngram_diff", 1, 0),
    // MAX_SHINGLE_DIFF_SETTING: the shingle filters' spread of sizes
    ("index.max_shingle_diff", 3, 0),
];
pub const INDEX_HIGHLIGHT_MAX_ANALYZED_OFFSET: &str = "index.highlight.max_analyzed_offset";
pub const INDEX_HIGHLIGHT_MAX_NUMBER_OF_FRAGMENTS: &str = "index.highlight.max_number_of_fragments";
pub const INDEX_ANALYZE_MAX_TOKEN_COUNT: &str = "index.analyze.max_token_count";
pub const INDEX_ANALYZE_MAX_CHAR_COUNT: &str = "index.analyze.max_char_count";
pub const INDEX_MAX_RESULT_WINDOW: &str = "index.max_result_window";
pub const INDEX_MAX_RESCORE_WINDOW: &str = "index.max_rescore_window";
pub const INDEX_MAX_TERMS_COUNT: &str = "index.max_terms_count";

pub fn is_search_limit(key: &str) -> bool {
    SEARCH_LIMIT_SETTINGS.iter().any(|(k, ..)| *k == key)
}

/// Setting.intSetting's parser for a search limit.
pub fn parse_search_limit(key: &str, text: &str) -> Result<i64, EsException> {
    let (_, _, min) = SEARCH_LIMIT_SETTINGS.iter().find(|(k, ..)| *k == key).expect("a search limit");
    parse_int_setting(text, *min, i32::MAX as i64, key)
}

/// A search limit of an index (Setting.get over its settings, whose
/// values were validated as they were set).
pub fn search_limit(get: &dyn Fn(&str) -> Option<String>, key: &str) -> i64 {
    let (_, default, _) = SEARCH_LIMIT_SETTINGS.iter().find(|(k, ..)| *k == key).expect("a search limit");
    match get(key) {
        Some(text) => parse_search_limit(key, &text).unwrap_or(*default),
        None if key == INDEX_MAX_RESCORE_WINDOW => search_limit(get, INDEX_MAX_RESULT_WINDOW),
        None => *default,
    }
}

/// IndexMode, in declaration order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndexMode {
    Standard,
    TimeSeries,
    Logsdb,
    Lookup,
    Columnar,
    LogsdbColumnar,
    VectordbDocument,
    VectordbColumnar,
}

impl IndexMode {
    pub fn name(self) -> &'static str {
        match self {
            IndexMode::Standard => "standard",
            IndexMode::TimeSeries => "time_series",
            IndexMode::Logsdb => "logsdb",
            IndexMode::Lookup => "lookup",
            IndexMode::Columnar => "columnar",
            IndexMode::LogsdbColumnar => "logsdb_columnar",
            IndexMode::VectordbDocument => "vectordb_document",
            IndexMode::VectordbColumnar => "vectordb_columnar",
        }
    }
}

impl IndexMode {
    /// IndexMode.isColumnar: time_series, logsdb and the strictly columnar
    /// modes
    pub fn is_columnar(self) -> bool {
        matches!(
            self,
            IndexMode::TimeSeries
                | IndexMode::Logsdb
                | IndexMode::Columnar
                | IndexMode::LogsdbColumnar
                | IndexMode::VectordbColumnar
        )
    }

    /// IndexMode.isStrictColumnar
    pub fn is_strict_columnar(self) -> bool {
        matches!(self, IndexMode::Columnar | IndexMode::LogsdbColumnar | IndexMode::VectordbColumnar)
    }

    /// logsdb or logsdb_columnar (the modes several defaults name together)
    pub fn logsdb_like(self) -> bool {
        matches!(self, IndexMode::Logsdb | IndexMode::LogsdbColumnar)
    }

    /// IndexMode.getDefaultCodec: best_compression for logsdb and the
    /// strictly columnar modes, else default
    pub fn default_codec_best_compression(self) -> bool {
        self == IndexMode::Logsdb || self.is_strict_columnar()
    }
}

/// IndexMode.fromString
pub fn index_mode_from_string(text: &str) -> Result<IndexMode, EsException> {
    const ALL: [IndexMode; 8] = [
        IndexMode::Standard,
        IndexMode::TimeSeries,
        IndexMode::Logsdb,
        IndexMode::Lookup,
        IndexMode::Columnar,
        IndexMode::LogsdbColumnar,
        IndexMode::VectordbDocument,
        IndexMode::VectordbColumnar,
    ];
    let lower = text.to_lowercase();
    ALL.into_iter().find(|m| m.name() == lower).ok_or_else(|| {
        let names: Vec<&str> = ALL.iter().map(|m| m.name()).collect();
        EsException::illegal_argument(format!(
            "[{text}] is an invalid index mode, valid modes are: [{}]",
            names.join(",")
        ))
    })
}

/// IndexSettings.MODE's parser (Setting.enumSetting).
pub fn parse_index_mode(text: &str) -> Result<IndexMode, EsException> {
    parse_enum(
        text,
        "org.elasticsearch.index.IndexMode",
        &[
            ("STANDARD", IndexMode::Standard),
            ("TIME_SERIES", IndexMode::TimeSeries),
            ("LOGSDB", IndexMode::Logsdb),
            ("LOOKUP", IndexMode::Lookup),
            ("COLUMNAR", IndexMode::Columnar),
            ("LOGSDB_COLUMNAR", IndexMode::LogsdbColumnar),
            ("VECTORDB_DOCUMENT", IndexMode::VectordbDocument),
            ("VECTORDB_COLUMNAR", IndexMode::VectordbColumnar),
        ],
    )
}

/// IndexSettings.USE_TIME_SERIES_DOC_VALUES_FORMAT_SETTING, its block size
/// companions and TIME_SERIES_ES87TSDB_CODEC_ENABLED_SETTING: booleans,
/// Property.IndexScope and Property.Final.
pub const INDEX_USE_TIME_SERIES_DOC_VALUES_FORMAT: &str = "index.use_time_series_doc_values_format";
pub const INDEX_USE_TIME_SERIES_DOC_VALUES_FORMAT_LARGE_BLOCK_SIZE: &str =
    "index.use_time_series_doc_values_format_large_block_size";
pub const INDEX_USE_TIME_SERIES_DOC_VALUES_FORMAT_LARGE_BINARY_BLOCK_SIZE: &str =
    "index.use_time_series_doc_values_format_large_binary_block_size";
pub const INDEX_TIME_SERIES_ES87TSDB_CODEC_ENABLED: &str = "index.time_series.es87tsdb_codec.enabled";
/// IndexSettings.TIME_SERIES_ES95_CODEC_ENABLED_SETTING (read for the
/// indices it is persisted on; not taken at creation)
pub const INDEX_TIME_SERIES_ES95_CODEC_ENABLED: &str = "index.time_series.es95_codec.enabled";
/// IndexSettings.USE_DOC_VALUES_SKIPPER: boolean, Property.IndexScope and
/// Property.Final; defaults to false for the standard and lookup modes
pub const INDEX_MAPPING_USE_DOC_VALUES_SKIPPER: &str = "index.mapping.use_doc_values_skipper";
/// IndexSettings.USE_ES_812_POSTINGS_FORMAT: boolean, Property.IndexScope
/// and Property.Final; defaults to IndexMode.isColumnar (true for
/// time_series, false for the standard and lookup modes)
pub const INDEX_USE_LEGACY_POSTINGS_FORMAT: &str = "index.use_legacy_postings_format";
/// The boolean, Final settings that shape how postings and doc values are
/// written.
pub const CODEC_FORMAT_SETTINGS: [&str; 6] = [
    INDEX_USE_TIME_SERIES_DOC_VALUES_FORMAT,
    INDEX_USE_TIME_SERIES_DOC_VALUES_FORMAT_LARGE_BLOCK_SIZE,
    INDEX_USE_TIME_SERIES_DOC_VALUES_FORMAT_LARGE_BINARY_BLOCK_SIZE,
    INDEX_TIME_SERIES_ES87TSDB_CODEC_ENABLED,
    INDEX_MAPPING_USE_DOC_VALUES_SKIPPER,
    INDEX_USE_LEGACY_POSTINGS_FORMAT,
];

/// EngineConfig.INDEX_CODEC_SETTING (Property.IndexScope, not dynamic).
pub const INDEX_CODEC: &str = "index.codec";

/// The codec names Codec.availableCodecs() holds in 9.6.0 besides
/// CodecService's (the SPI registrations of the server and of Lucene's core
/// and backward-codecs jars): index.codec accepts them; no index here is
/// written with any of them.
const SPI_CODEC_NAMES: [&str; 23] = [
    "Elasticsearch814",
    "Elasticsearch816",
    "Elasticsearch900",
    "Elasticsearch900Lucene101",
    "Elasticsearch92Lucene103",
    "Elasticsearch96",
    "ES93TSDBDefaultCompressionLucene103Codec",
    "ES94TSDBBestCompressionLucene104Codec",
    "Lucene104",
    "Lucene80",
    "Lucene84",
    "Lucene86",
    "Lucene87",
    "Lucene90",
    "Lucene91",
    "Lucene912",
    "Lucene92",
    "Lucene94",
    "Lucene95",
    "Lucene99",
    "Lucene100",
    "Lucene101",
    "Lucene103",
];

/// EngineConfig.INDEX_CODEC_SETTING's parser: CodecService's names and the
/// available codecs pass, others fail. Of them this node writes `default`
/// (and its alias `legacy_default`) and `best_compression`; the others fail
/// as not supported (legacy_best_compression compresses with the JDK's
/// DEFLATE, lucene_default and the SPI codecs drop Elasticsearch's formats).
pub fn parse_codec(value: &str) -> Result<bool, EsException> {
    match value {
        "default" | "legacy_default" => Ok(false),
        "best_compression" => Ok(true),
        "legacy_best_compression" | "lucene_default" => {
            Err(EsException::not_supported(format!("index setting [{INDEX_CODEC}] set to [{value}] is not supported yet")))
        }
        v if SPI_CODEC_NAMES.contains(&v) => {
            Err(EsException::not_supported(format!("index setting [{INDEX_CODEC}] set to [{value}] is not supported yet")))
        }
        v => Err(EsException::illegal_argument(format!(
            "unknown value for [{INDEX_CODEC}] must be one of [default, best_compression] but was: {v}"
        ))),
    }
}

/// The formats an index's codec settings choose (index.codec, which
/// defaults to indexMode.getDefaultCodec(): `default` for the standard,
/// lookup and time_series modes, `best_compression` for logsdb; the
/// doc-values format settings).
pub fn codec_options(get: &dyn Fn(&str) -> Option<String>) -> Result<es_codec::es_writer::CodecOptions, EsException> {
    Ok(es_codec::es_writer::CodecOptions {
        tsdb_doc_values: tsdb_doc_values(get)?,
        zstd_stored_fields: match get(INDEX_CODEC) {
            Some(c) => parse_codec(&c)?,
            None => settings_index_mode(get).default_codec_best_compression(),
        },
        synthetic_id: synthetic_id(get)?,
        es812_postings: es812_postings(get)?,
        // the mapping decides it at each write (engine::codec_options_for)
        plain_id_postings: false,
        vectordb_columnar: settings_index_mode(get) == IndexMode::VectordbColumnar,
    })
}

/// PerFieldFormatSupplier.getDefaultPostingsFormat for an index created
/// on or after UPGRADE_TO_LUCENE_10_3_0 (every index this node creates):
/// ES812Postings when index.use_legacy_postings_format, whose default is
/// IndexMode.isColumnar (of the modes taken here: time_series and logsdb).
pub fn es812_postings(get: &dyn Fn(&str) -> Option<String>) -> Result<bool, EsException> {
    match get(INDEX_USE_LEGACY_POSTINGS_FORMAT) {
        Some(text) => parse_bool_setting(&text),
        None => Ok(settings_index_mode(get).is_columnar()),
    }
}

/// IndexSettings.useTimeSeriesSyntheticId: index.mapping.synthetic_id,
/// which defaults to true for a time_series index whose codec is default
/// or best_compression (the indices this version creates), with the
/// default bloom filter parameters of SyntheticIdBloomFilterSettings (its
/// index.mapping.synthetic_id.bloom_filter.* settings are not taken at
/// index creation yet).
pub fn synthetic_id(
    get: &dyn Fn(&str) -> Option<String>,
) -> Result<Option<es_codec::es94_bloom_dv::BloomParams>, EsException> {
    let enabled = match get(crate::time_series::INDEX_MAPPING_SYNTHETIC_ID) {
        Some(v) => parse_bool_setting(&v)?,
        None => {
            let codec = get(INDEX_CODEC).unwrap_or_else(|| "default".into());
            settings_index_mode(get) == IndexMode::TimeSeries
                && (codec.eq_ignore_ascii_case("default") || codec.eq_ignore_ascii_case("best_compression"))
        }
    };
    Ok(enabled.then(es_codec::es94_bloom_dv::BloomParams::default))
}

/// IndexVersions.STATELESS_SKIPPERS_ENABLED_FOR_TSDB
const STATELESS_SKIPPERS_ENABLED_FOR_TSDB: i32 = 9_057_000;
/// IndexVersions.SKIPPERS_ENABLED_BY_DEFAULT_IN_LOGSDB
const SKIPPERS_ENABLED_BY_DEFAULT_IN_LOGSDB: i32 = 9_081_000;
/// IndexVersions.SKIPPERS_ENABLED_BY_DEFAULT
const SKIPPERS_ENABLED_BY_DEFAULT: i32 = 9_043_000;
/// IndexVersions.SKIPPER_DEFAULTS_ONLY_ON_TSDB
const SKIPPER_DEFAULTS_ONLY_ON_TSDB: i32 = 9_052_000;
/// IndexVersions.DISABLE_NORMS_BY_DEFAULT_FOR_LOGSDB_AND_TSDB
const DISABLE_NORMS_BY_DEFAULT_FOR_LOGSDB_AND_TSDB: i32 = 9_036_000;
/// IndexVersions.TEXT_INDEX_OPTIONS_DOCS_BY_DEFAULT_IN_COLUMNAR
const TEXT_INDEX_OPTIONS_DOCS_BY_DEFAULT_IN_COLUMNAR: i32 = 9_120_000;

/// The version an index was created with (settings that hold none are an
/// index being created: the current version).
fn created_version(get: &dyn Fn(&str) -> Option<String>) -> i32 {
    get("index.version.created").and_then(|v| v.parse::<i32>().ok()).unwrap_or(es_codec::index_metadata::INDEX_VERSION_CURRENT)
}

/// IndexSettings.useDocValuesSkipper: index.mapping.use_doc_values_skipper.
/// Its default: true for a time_series index created on or after
/// STATELESS_SKIPPERS_ENABLED_FOR_TSDB, and for a logsdb or strictly
/// columnar index created on or after SKIPPERS_ENABLED_BY_DEFAULT_IN_LOGSDB;
/// false for the standard and lookup modes.
pub fn doc_values_skipper(get: &dyn Fn(&str) -> Option<String>) -> Result<bool, EsException> {
    if let Some(text) = get(INDEX_MAPPING_USE_DOC_VALUES_SKIPPER) {
        return parse_bool_setting(&text);
    }
    let created = created_version(get);
    Ok(match settings_index_mode(get) {
        IndexMode::TimeSeries => created >= STATELESS_SKIPPERS_ENABLED_FOR_TSDB,
        m if m == IndexMode::Logsdb || m.is_strict_columnar() => created >= SKIPPERS_ENABLED_BY_DEFAULT_IN_LOGSDB,
        _ => false,
    })
}

/// IndexSettings.useDocValuesSkipperForHostName: the
/// index.mapping.use_doc_values_skipper given, else whether the index was
/// created between SKIPPERS_ENABLED_BY_DEFAULT and
/// SKIPPER_DEFAULTS_ONLY_ON_TSDB.
fn doc_values_skipper_for_host_name(get: &dyn Fn(&str) -> Option<String>) -> Result<bool, EsException> {
    match get(INDEX_MAPPING_USE_DOC_VALUES_SKIPPER) {
        Some(text) => parse_bool_setting(&text),
        None => Ok((SKIPPERS_ENABLED_BY_DEFAULT..SKIPPER_DEFAULTS_ONLY_ON_TSDB).contains(&created_version(get))),
    }
}

/// What an index's mode, version and sort change in its mappers
/// (TextFieldMapper's norms default, DateFieldMapper.indexType for
/// @timestamp, KeywordFieldMapper.shouldUseHostnameSkipper).
pub fn mode_defaults(
    get: &dyn Fn(&str) -> Option<String>,
    sort: &[crate::index_sort::SortSpec],
) -> Result<es_data::mapping::ModeDefaults, EsException> {
    let mode = settings_index_mode(get);
    let sorted_on = |field: &str| sort.iter().any(|s| s.field == field);
    Ok(es_data::mapping::ModeDefaults {
        text_norms_off: mode.is_columnar()
            && mode != IndexMode::VectordbColumnar
            && created_version(get) >= DISABLE_NORMS_BY_DEFAULT_FOR_LOGSDB_AND_TSDB,
        text_docs_by_default: mode.is_strict_columnar()
            && mode != IndexMode::VectordbColumnar
            && created_version(get) >= TEXT_INDEX_OPTIONS_DOCS_BY_DEFAULT_IN_COLUMNAR,
        timestamp_skipper: mode == IndexMode::Logsdb && sorted_on(es_data::document::TIMESTAMP_FIELD),
        host_name_skipper: mode.logsdb_like()
            && sorted_on(es_data::mapping::HOST_NAME_FIELD)
            && doc_values_skipper_for_host_name(get)?,
        ts_doc_values_format: match get(INDEX_USE_TIME_SERIES_DOC_VALUES_FORMAT) {
            Some(text) => parse_bool_setting(&text)?,
            None => mode.is_columnar(),
        },
        es812_postings: es812_postings(get)?,
        columnar: columnar_defaults(get)?,
        vectordb: matches!(mode, IndexMode::VectordbDocument | IndexMode::VectordbColumnar),
    })
}

/// IndexSettings.INDEX_DISABLED_BY_DEFAULT (Property.IndexScope,
/// Property.Final): the `index` default of the mappers that read it, by
/// default whether the index mode is strictly columnar.
pub const INDEX_MAPPING_INDEX_DISABLED_BY_DEFAULT: &str = "index.mapping.index_disabled_by_default";
/// IndexSettings.USE_COLUMNAR_ID_BY_DEFAULT (Property.IndexScope,
/// Property.Final): the `_id` mapper's default mode, columnar when the
/// index mode is strictly columnar (indices created on or after
/// MAPPING_ID_MODE_DEFAULT).
pub const INDEX_MAPPING_USE_COLUMNAR_ID_BY_DEFAULT: &str = "index.mapping.use_columnar_id_mode_by_default";
/// FieldMapper.DOC_VALUES_MULTI_VALUE_SETTING, DOC_VALUES_NULLABILITY_SETTING
/// (booleans, true by default) and DOC_VALUES_ON_FAILURE_SETTING (FAIL or
/// IGNORE, FAIL by default), all Property.IndexScope, Property.Final: the
/// defaults of the doc_values sub-parameters of a strictly columnar index.
pub const INDEX_MAPPING_DOC_VALUES_MULTI_VALUE: &str = "index.mapping.doc_values.multi_value";
pub const INDEX_MAPPING_DOC_VALUES_NULLABILITY: &str = "index.mapping.doc_values.nullability";
pub const INDEX_MAPPING_DOC_VALUES_ON_FAILURE: &str = "index.mapping.doc_values.on_failure";
/// IndexSettings.NON_INDEXED_FIELD_MAX_VALUE_LENGTH_SETTING (Property.IndexScope,
/// Property.Final): the longest value a field without terms takes in a
/// strictly columnar index, 1mb by default, between IndexWriter.MAX_TERM_LENGTH
/// and Integer.MAX_VALUE bytes; only a strictly columnar index takes it.
pub const INDEX_MAPPING_NON_INDEXED_FIELD_MAX_VALUE_LENGTH: &str = "index.mapping.non_indexed_field.max_value_length";
/// The strictly columnar modes' mapping settings.
pub const COLUMNAR_MAPPING_SETTINGS: [&str; 6] = [
    INDEX_MAPPING_INDEX_DISABLED_BY_DEFAULT,
    INDEX_MAPPING_USE_COLUMNAR_ID_BY_DEFAULT,
    INDEX_MAPPING_DOC_VALUES_MULTI_VALUE,
    INDEX_MAPPING_DOC_VALUES_NULLABILITY,
    INDEX_MAPPING_DOC_VALUES_ON_FAILURE,
    INDEX_MAPPING_NON_INDEXED_FIELD_MAX_VALUE_LENGTH,
];
/// IndexWriter.MAX_TERM_LENGTH
const MAX_TERM_LENGTH: i64 = 32766;
/// NON_INDEXED_FIELD_MAX_VALUE_LENGTH_SETTING's default, 1mb
const NON_INDEXED_FIELD_MAX_VALUE_LENGTH_DEFAULT: i64 = 1024 * 1024;
/// IndexVersions.MAPPING_ID_MODE_DEFAULT
const MAPPING_ID_MODE_DEFAULT: i32 = 9_101_0_00;

/// DocValuesParameter.Values.OnFailure read by Setting.enumSetting.
fn parse_on_failure(text: &str) -> Result<es_data::mapping::OnFailure, EsException> {
    use es_data::mapping::OnFailure;
    parse_enum(
        text,
        "org.elasticsearch.index.mapper.FieldMapper.DocValuesParameter.Values.OnFailure",
        &[("FAIL", OnFailure::Fail), ("IGNORE", OnFailure::Ignore)],
    )
}

/// Setting.parseByteSize of NON_INDEXED_FIELD_MAX_VALUE_LENGTH_SETTING.
fn parse_non_indexed_max_value_length(text: &str) -> Result<i64, EsException> {
    let key = INDEX_MAPPING_NON_INDEXED_FIELD_MAX_VALUE_LENGTH;
    let size = crate::translog_settings::bytes_setting(text, key)?.bytes;
    if size < MAX_TERM_LENGTH {
        return Err(EsException::illegal_argument(format!("failed to parse value [{text}] for setting [{key}], must be >= [{MAX_TERM_LENGTH}b]")));
    }
    if size > i32::MAX as i64 {
        return Err(EsException::illegal_argument(format!(
            "failed to parse value [{text}] for setting [{key}], must be <= [{}b]",
            i32::MAX
        )));
    }
    Ok(size)
}

/// One of COLUMNAR_MAPPING_SETTINGS read and validated (the max value
/// length's validator reads the index mode).
fn validate_columnar_mapping_setting(key: &str, text: &str, mode: IndexMode) -> Result<(), EsException> {
    match key {
        INDEX_MAPPING_DOC_VALUES_ON_FAILURE => parse_on_failure(text).map(|_| ()),
        INDEX_MAPPING_NON_INDEXED_FIELD_MAX_VALUE_LENGTH => {
            parse_non_indexed_max_value_length(text)?;
            if !mode.is_strict_columnar() {
                return Err(EsException::illegal_argument(format!(
                    "The setting [{key}] is only permitted when [{INDEX_MODE}] is a columnar index mode. Current mode: [{}].",
                    mode.name()
                )));
            }
            Ok(())
        }
        _ => {
            let on = parse_bool_setting(text)?;
            // read by the mappers of every mode; this node applies them in
            // the strictly columnar ones only
            if on
                && !mode.is_strict_columnar()
                && matches!(key, INDEX_MAPPING_INDEX_DISABLED_BY_DEFAULT | INDEX_MAPPING_USE_COLUMNAR_ID_BY_DEFAULT)
            {
                return Err(EsException::not_supported(format!(
                    "index setting [{key}] set to [true] in the [{}] index mode is not supported yet",
                    mode.name()
                )));
            }
            Ok(())
        }
    }
}

/// What a strictly columnar index's settings give its mappers (None for
/// another mode): the doc_values sub-parameter defaults
/// (DocValuesParameter.defaultValues), whether fields are left out of the
/// index unless they say otherwise, the `_id` mode, the longest value a
/// field without terms takes.
pub fn columnar_defaults(get: &dyn Fn(&str) -> Option<String>) -> Result<Option<es_data::mapping::ColumnarDefaults>, EsException> {
    let mode = settings_index_mode(get);
    let flag = |key: &str, default: bool| -> Result<bool, EsException> {
        get(key).map(|t| parse_bool_setting(&t)).transpose().map(|v| v.unwrap_or(default))
    };
    // read in every mode (the settings are index scoped), used in the
    // strictly columnar ones
    let index_disabled = flag(INDEX_MAPPING_INDEX_DISABLED_BY_DEFAULT, mode.is_strict_columnar())?;
    let columnar_id = flag(INDEX_MAPPING_USE_COLUMNAR_ID_BY_DEFAULT, mode.is_strict_columnar() && created_version(get) >= MAPPING_ID_MODE_DEFAULT)?;
    if !mode.is_strict_columnar() {
        return Ok(None);
    }
    Ok(Some(es_data::mapping::ColumnarDefaults {
        mode_name: mode.name(),
        multi_value: flag(INDEX_MAPPING_DOC_VALUES_MULTI_VALUE, true)?,
        nullability: flag(INDEX_MAPPING_DOC_VALUES_NULLABILITY, true)?,
        on_failure: get(INDEX_MAPPING_DOC_VALUES_ON_FAILURE).map(|t| parse_on_failure(&t)).transpose()?.unwrap_or_default(),
        index_disabled_by_default: index_disabled,
        columnar_id_by_default: columnar_id,
        non_indexed_max_value_length: match get(INDEX_MAPPING_NON_INDEXED_FIELD_MAX_VALUE_LENGTH) {
            Some(t) => parse_non_indexed_max_value_length(&t)?,
            None => NON_INDEXED_FIELD_MAX_VALUE_LENGTH_DEFAULT,
        },
        search_optimized: mode == IndexMode::VectordbColumnar,
    }))
}

/// IndexSettings.SEQ_NO_INDEX_OPTIONS_SETTING (Property.IndexScope,
/// Property.Final): how _seq_no is indexed, POINTS_AND_DOC_VALUES or
/// DOC_VALUES_ONLY (numeric doc values with a range skip index, no points).
/// Its default follows index.disable_sequence_numbers and the index mode
/// (seq_no_doc_values_only).
pub const INDEX_SEQ_NO_INDEX_OPTIONS: &str = "index.seq_no.index_options";

/// IndexVersions.SEQ_NO_WITHOUT_POINTS
const SEQ_NO_WITHOUT_POINTS: i32 = 9_027_000;

/// IndexSettings.DISABLE_SEQUENCE_NUMBERS (Property.IndexScope,
/// Property.Final): the index keeps its sequence numbers to itself.
pub const INDEX_DISABLE_SEQUENCE_NUMBERS: &str = "index.disable_sequence_numbers";

/// IndexVersions.DISABLE_SEQUENCE_NUMBERS,
/// COLUMNAR_DISABLE_SEQUENCE_NUMBERS_DATA_STREAMS_ONLY,
/// UPGRADE_TO_LUCENE_10_5_1 and COLUMNAR_DOC_VALUES_CODEC_FEATURE_FLAG
const DISABLE_SEQUENCE_NUMBERS_VERSION: i32 = 9_074_000;
const COLUMNAR_DISABLE_SEQUENCE_NUMBERS_DATA_STREAMS_ONLY: i32 = 9_108_000;
const UPGRADE_TO_LUCENE_10_5_1: i32 = 9_111_000;
const COLUMNAR_DOC_VALUES_CODEC_FEATURE_FLAG: i32 = 9_112_000;

/// IndexSettings.sequenceNumbersDisabled: the setting when stored, else
/// its default: true for a strictly columnar index created between
/// DISABLE_SEQUENCE_NUMBERS and COLUMNAR_DISABLE_SEQUENCE_NUMBERS_DATA_STREAMS_ONLY,
/// or by a stateful 9.5.2 or later node (createdInStateful95: this node
/// is stateful); false otherwise (IndexModeSettingsProvider sets it on
/// the columnar backing indices of data streams, which this node does not
/// create).
pub fn sequence_numbers_disabled(get: &dyn Fn(&str) -> Option<String>) -> Result<bool, EsException> {
    if let Some(text) = get(INDEX_DISABLE_SEQUENCE_NUMBERS) {
        return parse_bool_setting(&text);
    }
    if !settings_index_mode(get).is_strict_columnar() {
        return Ok(false);
    }
    let created = get("index.version.created").and_then(|v| v.parse::<i32>().ok()).unwrap_or(es_codec::index_metadata::INDEX_VERSION_CURRENT);
    Ok((DISABLE_SEQUENCE_NUMBERS_VERSION..COLUMNAR_DISABLE_SEQUENCE_NUMBERS_DATA_STREAMS_ONLY).contains(&created)
        || (UPGRADE_TO_LUCENE_10_5_1..COLUMNAR_DOC_VALUES_CODEC_FEATURE_FLAG).contains(&created))
}

/// IndexSettings.seqNoIndexOptions() == DOC_VALUES_ONLY: the setting when
/// stored, else its default: DOC_VALUES_ONLY when
/// index.disable_sequence_numbers is given true, else
/// indexModeSupportsSeqNoDocValuesOnly: a
/// strictly columnar mode, or a logsdb or time_series index created on or
/// after SEQ_NO_WITHOUT_POINTS (or with no version: IndexVersions.ZERO;
/// settings that hold no index.version.created here are the current
/// version's).
pub fn seq_no_doc_values_only(get: &dyn Fn(&str) -> Option<String>) -> Result<bool, EsException> {
    if let Some(text) = get(INDEX_SEQ_NO_INDEX_OPTIONS) {
        return parse_enum(
            &text,
            "org.elasticsearch.index.mapper.SeqNoFieldMapper.SeqNoIndexOptions",
            &[("DOC_VALUES_ONLY", true), ("POINTS_AND_DOC_VALUES", false)],
        );
    }
    // settings.getAsBoolean: the given value only, not the setting's default
    if get(INDEX_DISABLE_SEQUENCE_NUMBERS).map(|t| parse_bool_setting(&t)).transpose()?.unwrap_or(false) {
        return Ok(true);
    }
    let created = get("index.version.created").and_then(|v| v.parse::<i32>().ok()).unwrap_or(es_codec::index_metadata::INDEX_VERSION_CURRENT);
    Ok(match settings_index_mode(get) {
        IndexMode::Columnar | IndexMode::LogsdbColumnar | IndexMode::VectordbColumnar => true,
        IndexMode::Logsdb | IndexMode::TimeSeries => created >= SEQ_NO_WITHOUT_POINTS || created == 0,
        IndexMode::Standard | IndexMode::Lookup | IndexMode::VectordbDocument => false,
    })
}

/// The time series doc-values format's options when an index's doc values
/// use it (PerFieldFormatSupplier.useTSDBDocValuesFormat's index
/// conditions; TSDBDocValuesFormatSelector's format, large numeric block
/// and prefix partitions; the factories' large binary block), None when
/// they stay on Lucene90. The format setting defaults to
/// indexMode.isColumnar() and the large numeric block to indexMode.isTsdb():
/// true for time_series and logsdb, false for the standard and lookup
/// modes this node creates; the large numeric block defaults to
/// indexMode.isTsdb(), the large binary block to true. A time_series index
/// takes ES95 (index.time_series.es95_codec.enabled, true for the indices
/// this version creates) with the _tsid prefix partitions (its version
/// writes them), any other ES819.
pub fn tsdb_doc_values(
    get: &dyn Fn(&str) -> Option<String>,
) -> Result<Option<es_codec::tsdb_dv_writer::TsdbFormat>, EsException> {
    use es_codec::tsdb_dv_writer::{TsdbFormat, TsdbVariant, NUMERIC_BLOCK_SHIFT, NUMERIC_LARGE_BLOCK_SHIFT};
    let flag = |key: &str, default: bool| -> Result<bool, EsException> {
        get(key).map(|t| parse_bool_setting(&t)).transpose().map(|v| v.unwrap_or(default))
    };
    let mode = settings_index_mode(get);
    let tsdb = mode == IndexMode::TimeSeries;
    if !flag(INDEX_USE_TIME_SERIES_DOC_VALUES_FORMAT, mode.is_columnar())? || !flag(INDEX_TIME_SERIES_ES87TSDB_CODEC_ENABLED, true)? {
        return Ok(None);
    }
    let numeric_block_shift = if flag(INDEX_USE_TIME_SERIES_DOC_VALUES_FORMAT_LARGE_BLOCK_SIZE, tsdb)? {
        NUMERIC_LARGE_BLOCK_SHIFT
    } else {
        NUMERIC_BLOCK_SHIFT
    };
    let large_binary_block = flag(INDEX_USE_TIME_SERIES_DOC_VALUES_FORMAT_LARGE_BINARY_BLOCK_SIZE, true)?;
    let variant = if tsdb && flag(INDEX_TIME_SERIES_ES95_CODEC_ENABLED, true)? { TsdbVariant::Es95 } else { TsdbVariant::Es819 };
    Ok(Some(TsdbFormat { variant, numeric_block_shift, large_binary_block, prefix_partitions: tsdb, random_access: false }))
}

/// MapperService.INDEX_MAPPING_TOTAL_FIELDS_LIMIT_SETTING (Property.Dynamic):
/// a long of at least 0, 1000 by default.
pub const INDEX_MAPPING_TOTAL_FIELDS_LIMIT: &str = "index.mapping.total_fields.limit";
/// MapperService.INDEX_MAPPING_IGNORE_DYNAMIC_BEYOND_LIMIT_SETTING
/// (Property.Dynamic): a boolean whose default the index mode and version
/// give.
pub const INDEX_MAPPING_IGNORE_DYNAMIC_BEYOND_LIMIT: &str = "index.mapping.total_fields.ignore_dynamic_beyond_limit";
/// MapperService.INDEX_MAPPING_NESTED_DOCS_LIMIT_SETTING (Property.Dynamic):
/// a long of at least 0, 10000 by default.
pub const INDEX_MAPPING_NESTED_OBJECTS_LIMIT: &str = "index.mapping.nested_objects.limit";
/// MapperService.INDEX_MAPPING_ARRAY_OBJECTS_LIMIT_SETTING
/// (Property.Dynamic): a long of at least 1, 50000 by default.
pub const INDEX_MAPPING_ARRAY_OBJECTS_LIMIT: &str = "index.mapping.array_objects.limit";
/// MapperService.INDEX_MAPPING_FIELD_NAME_LENGTH_LIMIT_SETTING
/// (Property.Dynamic): a long of at least 1, Long.MAX_VALUE by default.
pub const INDEX_MAPPING_FIELD_NAME_LENGTH_LIMIT: &str = "index.mapping.field_name_length.limit";
/// MapperService.INDEX_MAPPING_IGNORE_DYNAMIC_BEYOND_FIELD_NAME_LENGTH_SETTING
/// (Property.Dynamic): a boolean, false by default.
pub const INDEX_MAPPING_IGNORE_DYNAMIC_BEYOND_FIELD_NAME_LENGTH: &str = "index.mapping.field_name_length.ignore_dynamic_beyond_limit";
/// The total fields settings, the dynamic_strings ones, the document
/// object limits and the field name length ones, all dynamic and read by
/// the document parser.
pub const MAPPING_LIMIT_SETTINGS: [&str; 8] = [
    INDEX_MAPPING_TOTAL_FIELDS_LIMIT,
    INDEX_MAPPING_IGNORE_DYNAMIC_BEYOND_LIMIT,
    INDEX_MAPPING_DYNAMIC_STRINGS_AUTO_TEXT,
    INDEX_MAPPING_DYNAMIC_STRINGS_AUTO_KEYWORD_SUBFIELD,
    INDEX_MAPPING_NESTED_OBJECTS_LIMIT,
    INDEX_MAPPING_ARRAY_OBJECTS_LIMIT,
    INDEX_MAPPING_FIELD_NAME_LENGTH_LIMIT,
    INDEX_MAPPING_IGNORE_DYNAMIC_BEYOND_FIELD_NAME_LENGTH,
];

/// IndexSettings.DYNAMIC_STRINGS_AUTO_TEXT (Property.Dynamic): a boolean,
/// false by default in the columnar and logsdb_columnar modes; whether a
/// dynamically mapped string becomes a text field rather than a keyword.
pub const INDEX_MAPPING_DYNAMIC_STRINGS_AUTO_TEXT: &str = "index.mapping.dynamic_strings.auto_text";
/// IndexSettings.DYNAMIC_STRINGS_AUTO_KEYWORD_SUBFIELD (Property.Dynamic):
/// a boolean, false by default in the strictly columnar modes; whether
/// such a text field gets the `keyword` multi-field.
pub const INDEX_MAPPING_DYNAMIC_STRINGS_AUTO_KEYWORD_SUBFIELD: &str = "index.mapping.dynamic_strings.auto_keyword_subfield";

/// The dynamic_strings settings, else their mode's defaults.
pub fn dynamic_strings(get: &dyn Fn(&str) -> Option<String>) -> Result<es_data::mapping::DynamicStrings, EsException> {
    let mode = settings_index_mode(get);
    let auto_text = match get(INDEX_MAPPING_DYNAMIC_STRINGS_AUTO_TEXT) {
        Some(text) => parse_bool_setting(&text)?,
        None => !matches!(mode, IndexMode::Columnar | IndexMode::LogsdbColumnar),
    };
    let auto_keyword_subfield = match get(INDEX_MAPPING_DYNAMIC_STRINGS_AUTO_KEYWORD_SUBFIELD) {
        Some(text) => parse_bool_setting(&text)?,
        None => !mode.is_strict_columnar(),
    };
    Ok(es_data::mapping::DynamicStrings { auto_text, auto_keyword_subfield })
}

/// IndexVersions.LOGSDB_DEFAULT_IGNORE_DYNAMIC_BEYOND_LIMIT_BACKPORT
const LOGSDB_DEFAULT_IGNORE_DYNAMIC_BEYOND_LIMIT_BACKPORT: i32 = 8_519_000;
/// IndexVersions.UPGRADE_TO_LUCENE_10_0_0
const UPGRADE_TO_LUCENE_10_0_0: i32 = 9_000_000;
/// IndexVersions.LOGSDB_DEFAULT_IGNORE_DYNAMIC_BEYOND_LIMIT
const LOGSDB_DEFAULT_IGNORE_DYNAMIC_BEYOND_LIMIT: i32 = 9_001_000;

/// The parser of a mapping limit setting: Setting.longSetting's (min 0,
/// or 1 for the array objects limit) or Setting.boolSetting's.
pub fn parse_mapping_limit(key: &str, text: &str) -> Result<(), EsException> {
    match key {
        INDEX_MAPPING_TOTAL_FIELDS_LIMIT | INDEX_MAPPING_NESTED_OBJECTS_LIMIT => parse_int_setting(text, 0, i64::MAX, key).map(|_| ()),
        INDEX_MAPPING_ARRAY_OBJECTS_LIMIT | INDEX_MAPPING_FIELD_NAME_LENGTH_LIMIT => parse_int_setting(text, 1, i64::MAX, key).map(|_| ()),
        _ => parse_bool_setting(text).map(|_| ()),
    }
}

/// IndexSettings.getMappingTotalFieldsLimit and
/// isIgnoreDynamicFieldsBeyondLimit: the settings, else their defaults
/// (1000; true for a logsdb or logsdb_columnar index created between
/// LOGSDB_DEFAULT_IGNORE_DYNAMIC_BEYOND_LIMIT_BACKPORT and
/// UPGRADE_TO_LUCENE_10_0_0 or on or after
/// LOGSDB_DEFAULT_IGNORE_DYNAMIC_BEYOND_LIMIT).
pub fn field_limits(get: &dyn Fn(&str) -> Option<String>) -> Result<es_data::mapping::FieldLimits, EsException> {
    let total = match get(INDEX_MAPPING_TOTAL_FIELDS_LIMIT) {
        Some(text) => parse_int_setting(&text, 0, i64::MAX, INDEX_MAPPING_TOTAL_FIELDS_LIMIT)?,
        None => es_data::mapping::DEFAULT_TOTAL_FIELDS_LIMIT,
    };
    let ignore_dynamic_beyond_limit = match get(INDEX_MAPPING_IGNORE_DYNAMIC_BEYOND_LIMIT) {
        Some(text) => parse_bool_setting(&text)?,
        None => {
            let created =
                get("index.version.created").and_then(|v| v.parse::<i32>().ok()).unwrap_or(es_codec::index_metadata::INDEX_VERSION_CURRENT);
            let logsdb_like = matches!(settings_index_mode(get), IndexMode::Logsdb | IndexMode::LogsdbColumnar);
            let new_version = (LOGSDB_DEFAULT_IGNORE_DYNAMIC_BEYOND_LIMIT_BACKPORT..UPGRADE_TO_LUCENE_10_0_0).contains(&created)
                || created >= LOGSDB_DEFAULT_IGNORE_DYNAMIC_BEYOND_LIMIT;
            logsdb_like && new_version
        }
    };
    let long = |key: &str, min: i64, default: u64| -> Result<u64, EsException> {
        match get(key) {
            Some(text) => Ok(parse_int_setting(&text, min, i64::MAX, key)? as u64),
            None => Ok(default),
        }
    };
    let nested_objects = long(INDEX_MAPPING_NESTED_OBJECTS_LIMIT, 0, es_data::mapping::NESTED_OBJECTS_LIMIT)?;
    let array_objects = long(INDEX_MAPPING_ARRAY_OBJECTS_LIMIT, 1, es_data::mapping::ARRAY_OBJECTS_LIMIT)?;
    let name_length = long(INDEX_MAPPING_FIELD_NAME_LENGTH_LIMIT, 1, i64::MAX as u64)?;
    let ignore_dynamic_names_beyond_limit = match get(INDEX_MAPPING_IGNORE_DYNAMIC_BEYOND_FIELD_NAME_LENGTH) {
        Some(text) => parse_bool_setting(&text)?,
        None => false,
    };
    Ok(es_data::mapping::FieldLimits {
        total,
        ignore_dynamic_beyond_limit,
        nested_objects,
        array_objects,
        name_length,
        ignore_dynamic_names_beyond_limit,
    })
}

/// FieldMapper.IGNORE_MALFORMED_SETTING (Property.IndexScope): a boolean,
/// true by default for a logsdb or logsdb_columnar index created on or
/// after ENABLE_IGNORE_MALFORMED_LOGSDB.
pub const INDEX_MAPPING_IGNORE_MALFORMED: &str = "index.mapping.ignore_malformed";
/// NumberFieldMapper.COERCE_SETTING (Property.IndexScope): a boolean, true
/// by default.
pub const INDEX_MAPPING_COERCE: &str = "index.mapping.coerce";
/// IndexSettings.IGNORE_ABOVE_SETTING (Property.IndexScope): an int of at
/// least 0, by default Mapper.IgnoreAbove.getIgnoreAboveDefaultValue
/// (8191 for a logsdb or logsdb_columnar index created on or after
/// ENABLE_IGNORE_ABOVE_LOGSDB, else Integer.MAX_VALUE).
pub const INDEX_MAPPING_IGNORE_ABOVE: &str = "index.mapping.ignore_above";
/// The settings mapping parameters take their defaults from; neither
/// dynamic nor final.
pub const MAPPING_PARAM_SETTINGS: [&str; 3] = [INDEX_MAPPING_IGNORE_MALFORMED, INDEX_MAPPING_COERCE, INDEX_MAPPING_IGNORE_ABOVE];
/// IndexSettings.INDEX_MAPPING_EXCLUDE_SOURCE_VECTORS_SETTING
/// (Property.IndexScope, Property.Final): a boolean, by default whether the
/// index was created on or after EXCLUDE_SOURCE_VECTORS_DEFAULT.
pub const INDEX_MAPPING_EXCLUDE_SOURCE_VECTORS: &str = "index.mapping.exclude_source_vectors";

/// PercolatorFieldMapper.INDEX_MAP_UNMAPPED_FIELDS_AS_TEXT_SETTING
/// (IndexScope only: static)
pub const INDEX_PERCOLATOR_MAP_UNMAPPED_FIELDS_AS_TEXT: &str = "index.percolator.map_unmapped_fields_as_text";
/// IndexVersions.EXCLUDE_SOURCE_VECTORS_DEFAULT
const EXCLUDE_SOURCE_VECTORS_DEFAULT: i32 = 9_035_0_00;

/// IndexVersions.ENABLE_IGNORE_MALFORMED_LOGSDB
const ENABLE_IGNORE_MALFORMED_LOGSDB: i32 = 8_514_000;
/// IndexVersions.ENABLE_IGNORE_ABOVE_LOGSDB
const ENABLE_IGNORE_ABOVE_LOGSDB: i32 = 8_517_000;
/// Mapper.IgnoreAbove.IGNORE_ABOVE_DEFAULT_VALUE_FOR_LOGSDB_INDICES
const IGNORE_ABOVE_DEFAULT_FOR_LOGSDB: i32 = 8191;

/// The parser of a parameter default setting: Setting.boolSetting's or
/// Setting.intSetting's (min 0).
pub fn parse_mapping_param(key: &str, text: &str) -> Result<(), EsException> {
    if key == INDEX_MAPPING_IGNORE_ABOVE {
        parse_int_setting(text, 0, i32::MAX as i64, key).map(|_| ())
    } else {
        parse_bool_setting(text).map(|_| ())
    }
}

/// The parameter defaults of an index's mappers: its settings, else the
/// defaults its mode and version give.
pub fn param_defaults(get: &dyn Fn(&str) -> Option<String>) -> Result<es_data::mapping::ParamDefaults, EsException> {
    let created = get("index.version.created").and_then(|v| v.parse::<i32>().ok()).unwrap_or(es_codec::index_metadata::INDEX_VERSION_CURRENT);
    let logsdb_like = matches!(settings_index_mode(get), IndexMode::Logsdb | IndexMode::LogsdbColumnar);
    let ignore_malformed = match get(INDEX_MAPPING_IGNORE_MALFORMED) {
        Some(text) => parse_bool_setting(&text)?,
        None => logsdb_like && created >= ENABLE_IGNORE_MALFORMED_LOGSDB,
    };
    let coerce = match get(INDEX_MAPPING_COERCE) {
        Some(text) => parse_bool_setting(&text)?,
        None => true,
    };
    let ignore_above = match get(INDEX_MAPPING_IGNORE_ABOVE) {
        Some(text) => parse_int_setting(&text, 0, i32::MAX as i64, INDEX_MAPPING_IGNORE_ABOVE)? as i32,
        None if logsdb_like && created >= ENABLE_IGNORE_ABOVE_LOGSDB => IGNORE_ABOVE_DEFAULT_FOR_LOGSDB,
        None => i32::MAX,
    };
    let exclude_source_vectors = match get(INDEX_MAPPING_EXCLUDE_SOURCE_VECTORS) {
        Some(text) => parse_bool_setting(&text)?,
        None => created >= EXCLUDE_SOURCE_VECTORS_DEFAULT,
    };
    let map_unmapped_fields_as_text = match get(INDEX_PERCOLATOR_MAP_UNMAPPED_FIELDS_AS_TEXT) {
        Some(text) => parse_bool_setting(&text)?,
        None => false,
    };
    Ok(es_data::mapping::ParamDefaults { ignore_malformed, coerce, ignore_above, exclude_source_vectors, map_unmapped_fields_as_text })
}

/// IndexSettings.LOGSDB_ROUTE_ON_SORT_FIELDS (Property.IndexScope,
/// Property.Final): a boolean, false by default. Set, a logsdb index may
/// take a routing path (IndexMode.LOGSDB.validateWithOtherSettings).
pub const INDEX_LOGSDB_ROUTE_ON_SORT_FIELDS: &str = "index.logsdb.route_on_sort_fields";

/// IndexSettings.SLICE_ENABLED (Property.IndexScope, Property.Final): a
/// boolean, false by default. Its validator refuses true while the
/// slice_indexing feature flag is off, as it is in a release build unless
/// the es.slice_indexing_feature_flag_enabled system property is true.
pub const INDEX_SLICE_ENABLED: &str = "index.slice.enabled";

/// SLICE_ENABLED's parser and validator (with this node's feature flag);
/// Ok(the value).
pub fn validate_slice_enabled(value: &str) -> Result<bool, EsException> {
    validate_slice_enabled_with(value, es_data::feature_flags::slice_indexing())
}

/// SLICE_ENABLED's parser and validators, the slice_indexing feature flag
/// given: true needs the flag, and is refused with index.mode=time_series.
pub fn validate_slice_enabled_with(value: &str, flag: bool) -> Result<bool, EsException> {
    let enabled = parse_bool_setting(value)?;
    if enabled && !flag {
        return Err(EsException::illegal_argument(format!(
            "unknown setting [{INDEX_SLICE_ENABLED}] please check that any required plugins are installed, \
             or check the breaking changes documentation for removed settings"
        )));
    }
    Ok(enabled)
}

/// IndexSettings.isSliceEnabled: the setting as validated when the index
/// was created (false unless true).
pub fn slice_enabled(get: &dyn Fn(&str) -> Option<String>) -> bool {
    get(INDEX_SLICE_ENABLED).is_some_and(|v| v == "true")
}

/// SLICE_ENABLED's validator against index.mode
pub fn validate_slice_with_mode(enabled: bool, mode: IndexMode) -> Result<(), EsException> {
    if enabled && mode == IndexMode::TimeSeries {
        return Err(EsException::illegal_argument(format!(
            "The setting [{INDEX_SLICE_ENABLED}] cannot be used with [{INDEX_MODE}=time_series]."
        )));
    }
    Ok(())
}

/// Store.INDEX_STORE_STATS_REFRESH_INTERVAL_SETTING (Property.IndexScope):
/// how long a shard's store size is reused before the directory is
/// measured again, 10s by default.
pub const INDEX_STORE_STATS_REFRESH_INTERVAL: &str = "index.store.stats_refresh_interval";

/// The setting's default (TimeValue.timeValueSeconds(10)).
pub const DEFAULT_STORE_STATS_REFRESH_INTERVAL_MS: TimeMillis = 10_000;

/// IndexSettings.QUERY_STRING_LENIENT_SETTING (Property.IndexScope): a
/// boolean, false by default; whether the query_string query is lenient
/// when it names no `lenient` of its own and does not search every field.
pub const INDEX_QUERY_STRING_LENIENT: &str = "index.query_string.lenient";

/// IndexSettings.ALLOW_UNMAPPED (Property.IndexScope, not dynamic): a
/// boolean, true by default; false makes the search context's
/// getFieldType fail on a name the mapping does not have.
pub const INDEX_QUERY_PARSE_ALLOW_UNMAPPED_FIELDS: &str = "index.query.parse.allow_unmapped_fields";

/// Setting.get of index.query.parse.allow_unmapped_fields (validated when
/// it was set).
pub fn allow_unmapped_fields(get: &dyn Fn(&str) -> Option<String>) -> bool {
    get(INDEX_QUERY_PARSE_ALLOW_UNMAPPED_FIELDS).and_then(|v| parse_bool_setting(&v).ok()).unwrap_or(true)
}

/// Setting.get of index.query_string.lenient (validated when it was set).
pub fn query_string_lenient(get: &dyn Fn(&str) -> Option<String>) -> bool {
    get(INDEX_QUERY_STRING_LENIENT).and_then(|v| parse_bool_setting(&v).ok()).unwrap_or(false)
}

/// IndexSettings.INDEX_SEARCH_IDLE_AFTER (Dynamic, IndexScope): a time
/// of at least 0ms, 30s by default; how long a shard goes without
/// searches before it is search idle (its scheduled refreshes skipped
/// until the next search).
pub const INDEX_SEARCH_IDLE_AFTER: &str = "index.search.idle.after";

/// IndexMetadata.INDEX_PRIORITY_SETTING: Setting.intSetting(1, min 0),
/// Dynamic. It orders the recovery of unassigned shards (and the health
/// report's affected indices); a single node opens every index at start.
pub const INDEX_PRIORITY: &str = "index.priority";

/// The value check of index.priority.
pub fn parse_index_priority(text: &str) -> Result<i64, EsException> {
    parse_int_setting(text, 0, i32::MAX as i64, INDEX_PRIORITY)
}

/// IndexSettings.LIFECYCLE_ORIGINATION_DATE_SETTING: Setting.longSetting
/// (-1, min -1), Dynamic. The date the data stream lifecycle counts an
/// index's age from (a past time series backing index carries its end).
pub const INDEX_LIFECYCLE_ORIGINATION_DATE: &str = "index.lifecycle.origination_date";

/// The value check of index.lifecycle.origination_date.
pub fn parse_lifecycle_origination_date(text: &str) -> Result<i64, EsException> {
    parse_int_setting(text, -1, i64::MAX, INDEX_LIFECYCLE_ORIGINATION_DATE)
}

/// Setting.timeSetting's parser for index.search.idle.after: the value in
/// milliseconds, at least 0.
pub fn parse_search_idle_after(text: &str) -> Result<TimeMillis, EsException> {
    let millis = parse_time_value(text, INDEX_SEARCH_IDLE_AFTER)?;
    if millis < 0 {
        return Err(EsException::illegal_argument(format!(
            // the minimum, TimeValue.timeValueMinutes(0), prints as 0m
            "failed to parse value [{text}] for setting [{INDEX_SEARCH_IDLE_AFTER}], must be >= [0m]"
        )));
    }
    Ok(millis)
}

/// Setting.get of index.search.idle.after (validated when it was set).
pub fn search_idle_after(get: &dyn Fn(&str) -> Option<String>) -> std::time::Duration {
    let millis = get(INDEX_SEARCH_IDLE_AFTER).and_then(|v| parse_search_idle_after(&v).ok()).unwrap_or(30_000);
    std::time::Duration::from_millis(millis as u64)
}

/// IndexSettings.WEIGHT_MATCHES_MODE_ENABLED_SETTING (Dynamic,
/// IndexScope): boolean, true by default; whether the unified highlighter
/// highlights with the query's matches (weight matches mode).
pub const INDEX_HIGHLIGHT_WEIGHT_MATCHES: &str = "index.highlight.weight_matches_mode.enabled";

/// Setting.get of index.highlight.weight_matches_mode.enabled (validated
/// when it was set).
pub fn highlight_weight_matches(get: &dyn Fn(&str) -> Option<String>) -> bool {
    get(INDEX_HIGHLIGHT_WEIGHT_MATCHES).and_then(|v| parse_bool_setting(&v).ok()).unwrap_or(true)
}

/// IndicesRequestCache.INDEX_CACHE_REQUEST_ENABLED_SETTING (Dynamic,
/// IndexScope): boolean, true by default; whether a search without the
/// request_cache parameter may use the shard request cache.
pub const INDEX_REQUESTS_CACHE_ENABLE: &str = crate::request_cache::INDEX_REQUESTS_CACHE_ENABLE;

/// IndexSettings.isRequestCacheEnabled (validated when it was set).
pub fn requests_cache_enabled(get: &dyn Fn(&str) -> Option<String>) -> bool {
    get(INDEX_REQUESTS_CACHE_ENABLE).and_then(|v| parse_bool_setting(&v).ok()).unwrap_or(true)
}

/// Setting.get of index.store.stats_refresh_interval (a plain
/// Setting.timeSetting: TimeValue.parseTimeValue, -1 allowed).
pub fn store_stats_refresh_interval(get: &dyn Fn(&str) -> Option<String>) -> Result<TimeMillis, EsException> {
    match get(INDEX_STORE_STATS_REFRESH_INTERVAL) {
        Some(v) => parse_time_value(&v, INDEX_STORE_STATS_REFRESH_INTERVAL),
        None => Ok(DEFAULT_STORE_STATS_REFRESH_INTERVAL_MS),
    }
}

/// The group setting of an index's analysis components
/// (AnalysisRegistry.INDEX_ANALYSIS_*: char_filter, tokenizer, filter,
/// analyzer, normalizer), read when the index service is built.
pub const INDEX_ANALYSIS_PREFIX: &str = "index.analysis.";

/// Whether this node takes an index setting at index creation (others
/// fail as feature_not_supported, D-0004).
pub fn is_supported_index_setting(key: &str) -> bool {
    SUPPORTED_INDEX_SETTINGS.contains(&key) || is_analysis_group_setting(key)
}

/// IndexModule.SIMILARITY_SETTINGS_PREFIX, with its dot.
pub const INDEX_SIMILARITY_PREFIX: &str = es_data::similarity::SIMILARITY_SETTINGS_PREFIX;

/// A setting of the `index.analysis.` or `index.similarity.` group
/// settings: the index's analyzers and similarities are built from them,
/// which validates them.
pub fn is_analysis_group_setting(key: &str) -> bool {
    key.starts_with(INDEX_ANALYSIS_PREFIX) || key.starts_with(INDEX_SIMILARITY_PREFIX)
}

/// AnalysisRegistry.build over an index's settings: its analyzers (the
/// shared empty set without analysis settings).
pub fn index_analyzers(
    settings: &BTreeMap<String, SettingValue>,
    index: &str,
) -> Result<std::sync::Arc<es_data::analysis::IndexAnalyzers>, EsException> {
    use es_data::analysis::IndexAnalyzers;
    if !settings.keys().any(|k| is_analysis_group_setting(k)) {
        return Ok(IndexAnalyzers::none());
    }
    IndexAnalyzers::build(settings, index).map(std::sync::Arc::new).map_err(analysis_exception)
}

impl CreateIndexSettings {
    /// The index.analysis.* settings given, as the index's settings keep
    /// them, and index.max_ngram_diff, index.max_shingle_diff and
    /// index.analyze.max_token_count when given (the n-gram, shingle and
    /// min_hash factories read them from the IndexSettings).
    /// index.routing_partition_size as given (validated), 1 by default.
    pub fn routing_partition_size(&self) -> i32 {
        self.mode_settings
            .iter()
            .find(|(k, _)| k == crate::time_series::INDEX_ROUTING_PARTITION_SIZE)
            .and_then(|(_, raw)| raw.as_text())
            .and_then(|t| t.parse().ok())
            .unwrap_or(1)
    }

    pub fn analysis_settings_map(&self) -> BTreeMap<String, SettingValue> {
        let mut map: BTreeMap<String, SettingValue> = self
            .analysis_settings
            .iter()
            .filter_map(|(k, raw)| {
                let v = match raw {
                    SettingRaw::Str(s) => SettingValue::Str(s.clone()),
                    SettingRaw::List(l) => SettingValue::List(l.clone()),
                    SettingRaw::Null => return None,
                };
                Some((k.clone(), v))
            })
            .collect();
        for (k, v) in self.limit_settings.iter().filter(|(k, _)| {
            k == INDEX_MAX_NGRAM_DIFF || k == INDEX_MAX_SHINGLE_DIFF || k == INDEX_ANALYZE_MAX_TOKEN_COUNT
        }) {
            map.insert(k.clone(), SettingValue::Str(v.clone()));
        }
        map
    }

    /// The analyzers an index of these settings is built with
    /// (IndexModule.newIndexService: after the directory factory).
    pub fn analyzers(&self, index: &str) -> Result<std::sync::Arc<es_data::analysis::IndexAnalyzers>, EsException> {
        self.check_directory_factory()?;
        index_analyzers(&self.analysis_settings_map(), index)
    }

    /// IndexModule.getDirectoryFactory over these settings' store type
    pub fn check_directory_factory(&self) -> Result<(), EsException> {
        let store_type = self.limit_settings.iter().find(|(n, _)| n == crate::store_type::INDEX_STORE_TYPE);
        crate::store_type::check_directory_factory(store_type.map(|(_, v)| v.as_str()))
    }
}

/// A NumberFormatException of this message (None: without one).
pub fn analysis_number_format(message: Option<String>) -> EsException {
    match message {
        Some(m) => EsException::java("number_format_exception", m),
        None => EsException { null_reason: true, ..EsException::java("number_format_exception", "") },
    }
}

/// The exception an analysis failure is thrown as.
pub fn analysis_exception(e: es_data::analysis::AnalysisError) -> EsException {
    use es_data::analysis::AnalysisError;
    match e {
        AnalysisError::IllegalArgument(r) => EsException::illegal_argument(r),
        AnalysisError::NotSupported(r) => EsException::not_supported(r),
        AnalysisError::IllegalState(r) => EsException::java("illegal_state_exception", r),
        // MapperException: an ElasticsearchException without a status
        AnalysisError::Mapper(r) => EsException::new("mapper_exception", r, 500),
        AnalysisError::IllegalArgumentNumberFormat { reason, number_format } => {
            EsException::illegal_argument(reason).with_cause(analysis_number_format(number_format))
        }
        AnalysisError::Wrapped { kind, reason, cause } => {
            let e = match kind {
                "illegal_argument_exception" => EsException::illegal_argument(reason),
                // ResourceNotFoundException (a missing synonyms set)
                "resource_not_found_exception" => EsException::new(kind, reason, 404),
                // exceptions that are not IllegalArgumentExceptions: a 500
                // (ExceptionsHelper.status)
                "runtime_exception"
                | "null_pointer_exception"
                | "array_index_out_of_bounds_exception"
                | "index_out_of_bounds_exception"
                | "string_index_out_of_bounds_exception" => {
                    EsException { status: 500, ..EsException::java(kind, reason) }
                }
                _ => EsException::java(kind, reason),
            };
            match cause {
                Some(cause) => e.with_cause(analysis_exception(*cause)),
                None => e,
            }
        }
        // an exception the node built (a script's ScriptException), as it
        // was rendered
        AnalysisError::Rendered { kind, reason, status, own_xcontent, java, null_reason, cause } => {
            let mut e = EsException::new(&kind, reason, status);
            e.own_xcontent = own_xcontent;
            e.is_elasticsearch = !java;
            e.null_reason = null_reason;
            match cause {
                Some(cause) => e.with_cause(analysis_exception(*cause)),
                None => e,
            }
        }
        // SettingsException: an ElasticsearchException without a status
        AnalysisError::Settings { reason, number_format } => {
            let e = EsException::new("settings_exception", reason, 500);
            match number_format {
                Some(n) => e.with_cause(EsException::java("number_format_exception", n)),
                None => e,
            }
        }
    }
}

/// The settings that decide how documents keep their source.
pub const SOURCE_SETTINGS: [&str; 3] =
    [INDEX_MAPPING_SOURCE_MODE, INDEX_MAPPING_SYNTHETIC_SOURCE_KEEP, INDEX_RECOVERY_USE_SYNTHETIC_SOURCE];

/// The index settings this node takes at index creation (others fail as
/// feature_not_supported, D-0004).
pub const SUPPORTED_INDEX_SETTINGS: [&str; 91] = [
    INDEX_DISABLE_SEQUENCE_NUMBERS,
    INDEX_SEQ_NO_INDEX_OPTIONS,
    INDEX_NUMBER_OF_SHARDS,
    INDEX_NUMBER_OF_REPLICAS,
    INDEX_REFRESH_INTERVAL,
    INDEX_NUMBER_OF_ROUTING_SHARDS,
    BLOCK_SETTINGS[0],
    BLOCK_SETTINGS[1],
    BLOCK_SETTINGS[2],
    BLOCK_SETTINGS[3],
    BLOCK_SETTINGS[4],
    SOURCE_SETTINGS[0],
    SOURCE_SETTINGS[1],
    SOURCE_SETTINGS[2],
    crate::index_sort::SORT_SETTINGS[0],
    crate::index_sort::SORT_SETTINGS[1],
    crate::index_sort::SORT_SETTINGS[2],
    crate::index_sort::SORT_SETTINGS[3],
    INDEX_AUTO_EXPAND_REPLICAS,
    INDEX_ROUTING_REBALANCE_ENABLE,
    INDEX_ROUTING_ALLOCATION_ENABLE,
    INDEX_MODE,
    INDEX_ROUTING_PATH,
    INDEX_DIMENSIONS,
    INDEX_DIMENSIONS_TSID_STRATEGY_ENABLED,
    SEARCH_LIMIT_SETTINGS[0].0,
    SEARCH_LIMIT_SETTINGS[1].0,
    SEARCH_LIMIT_SETTINGS[2].0,
    SEARCH_LIMIT_SETTINGS[3].0,
    SEARCH_LIMIT_SETTINGS[4].0,
    SEARCH_LIMIT_SETTINGS[5].0,
    SEARCH_LIMIT_SETTINGS[6].0,
    SEARCH_LIMIT_SETTINGS[7].0,
    SEARCH_LIMIT_SETTINGS[8].0,
    SEARCH_LIMIT_SETTINGS[9].0,
    SEARCH_LIMIT_SETTINGS[10].0,
    SEARCH_LIMIT_SETTINGS[11].0,
    SEARCH_LIMIT_SETTINGS[12].0,
    SEARCH_LIMIT_SETTINGS[13].0,
    CODEC_FORMAT_SETTINGS[0],
    CODEC_FORMAT_SETTINGS[1],
    CODEC_FORMAT_SETTINGS[2],
    CODEC_FORMAT_SETTINGS[3],
    CODEC_FORMAT_SETTINGS[4],
    CODEC_FORMAT_SETTINGS[5],
    INDEX_CODEC,
    crate::time_series::SETTINGS[0],
    crate::time_series::SETTINGS[1],
    crate::time_series::SETTINGS[2],
    crate::time_series::SETTINGS[3],
    crate::time_series::SETTINGS[4],
    MAPPING_LIMIT_SETTINGS[0],
    MAPPING_LIMIT_SETTINGS[1],
    MAPPING_LIMIT_SETTINGS[2],
    MAPPING_LIMIT_SETTINGS[3],
    MAPPING_LIMIT_SETTINGS[4],
    MAPPING_LIMIT_SETTINGS[5],
    MAPPING_LIMIT_SETTINGS[6],
    MAPPING_LIMIT_SETTINGS[7],
    MAPPING_PARAM_SETTINGS[0],
    MAPPING_PARAM_SETTINGS[1],
    MAPPING_PARAM_SETTINGS[2],
    INDEX_MAPPING_EXCLUDE_SOURCE_VECTORS,
    INDEX_PERCOLATOR_MAP_UNMAPPED_FIELDS_AS_TEXT,
    INDEX_LOGSDB_ROUTE_ON_SORT_FIELDS,
    INDEX_SLICE_ENABLED,
    crate::translog_settings::TRANSLOG_SETTINGS[0],
    crate::translog_settings::TRANSLOG_SETTINGS[1],
    crate::translog_settings::TRANSLOG_SETTINGS[2],
    crate::translog_settings::TRANSLOG_SETTINGS[3],
    crate::translog_settings::TRANSLOG_SETTINGS[4],
    crate::translog_settings::TRANSLOG_SETTINGS[5],
    crate::translog_settings::TRANSLOG_SETTINGS[6],
    crate::translog_settings::INDEX_SOFT_DELETES_ENABLED,
    crate::merge_scheduler::MERGE_SCHEDULER_SETTINGS[0],
    crate::merge_scheduler::MERGE_SCHEDULER_SETTINGS[1],
    crate::merge_scheduler::MERGE_SCHEDULER_SETTINGS[2],
    INDEX_STORE_STATS_REFRESH_INTERVAL,
    crate::store_type::INDEX_STORE_TYPE,
    INDEX_QUERY_STRING_LENIENT,
    INDEX_QUERY_PARSE_ALLOW_UNMAPPED_FIELDS,
    INDEX_HIGHLIGHT_WEIGHT_MATCHES,
    INDEX_REQUESTS_CACHE_ENABLE,
    INDEX_SEARCH_IDLE_AFTER,
    INDEX_PRIORITY,
    INDEX_LIFECYCLE_ORIGINATION_DATE,
    crate::ingest::DEFAULT_PIPELINE_SETTING,
    crate::ingest::FINAL_PIPELINE_SETTING,
    crate::time_series_provider::INDEX_LOOK_AHEAD_TIME,
    crate::time_series_provider::INDEX_LOOK_BACK_TIME,
    crate::time_series_provider::INDEX_MAPPING_COMBINE_DYNAMIC_UPDATES,
];

/// AutoExpandReplicas when enabled: the replicas follow the number of data
/// nodes an index may expand to, between min and max.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AutoExpandReplicas {
    pub min: i32,
    /// Integer.MAX_VALUE for `all`
    pub max: i32,
}

impl AutoExpandReplicas {
    /// calculateDesiredNumberOfReplicas
    pub fn desired_replicas(self, matching_data_nodes: i32) -> i32 {
        (matching_data_nodes - 1).max(self.min).min(self.max)
    }
}

/// AutoExpandReplicas.parse (None: `false`, disabled), as the setting's
/// parser: its failures are not wrapped by Setting.get.
pub fn parse_auto_expand_replicas(value: &str) -> Result<Option<AutoExpandReplicas>, EsException> {
    // Booleans.isFalse
    if value == "false" {
        return Ok(None);
    }
    let fail = |at: i64| {
        EsException::illegal_argument(format!("failed to parse [{INDEX_AUTO_EXPAND_REPLICAS}] from value: [{value}] at index {at}"))
    };
    let Some(dash) = value.find('-') else {
        return Err(fail(-1));
    };
    let parse_int = |s: &str| match java_parse_integer(s) {
        Some(v) if (i32::MIN as i128..=i32::MAX as i128).contains(&v) => Ok(v as i32),
        _ => Err(fail(dash as i64).with_cause(number_format(s))),
    };
    let min = parse_int(&value[..dash])?;
    let max_text = &value[dash + 1..];
    let max = if max_text == "all" { i32::MAX } else { parse_int(max_text)? };
    if min > max {
        return Err(EsException::illegal_argument(format!(
            "[{INDEX_AUTO_EXPAND_REPLICAS}] minReplicas must be =< maxReplicas but wasn't {min} > {max}"
        )));
    }
    Ok(Some(AutoExpandReplicas { min, max }))
}

/// INDEX_ROUTING_REBALANCE_ENABLE_SETTING's parser (Setting.enumSetting).
pub fn parse_rebalance_enable(value: &str) -> Result<(), EsException> {
    parse_enum(
        value,
        "org.elasticsearch.cluster.routing.allocation.decider.EnableAllocationDecider.Rebalance",
        &[("ALL", ()), ("PRIMARIES", ()), ("REPLICAS", ()), ("NONE", ())],
    )
}

/// A settings value as index_sort reads it.
pub fn raw_setting(raw: &SettingRaw) -> Option<crate::index_sort::RawSetting<'_>> {
    match raw {
        SettingRaw::Str(s) => Some(crate::index_sort::RawSetting::Str(s)),
        SettingRaw::List(l) => Some(crate::index_sort::RawSetting::List(l)),
        SettingRaw::Null => None,
    }
}

/// Setting.enumSetting's parser: Enum.valueOf of the upper-cased text,
/// "No enum constant" and the class's canonical name when nothing matches.
fn parse_enum<T: Copy>(text: &str, class: &str, values: &[(&str, T)]) -> Result<T, EsException> {
    let upper = text.to_uppercase();
    values
        .iter()
        .find(|(name, _)| *name == upper)
        .map(|(_, v)| *v)
        .ok_or_else(|| EsException::illegal_argument(format!("No enum constant {class}.{upper}")))
}

/// IndexSettings.INDEX_MAPPER_SOURCE_MODE_SETTING read and validated for
/// an index of mode `index_mode`: the strictly columnar modes take
/// SYNTHETIC and COLUMNAR_STORED, the others every mode but
/// COLUMNAR_STORED (IndexMode.supportedSourceModes).
fn parse_source_mode(text: &str, index_mode: IndexMode) -> Result<SourceMode, EsException> {
    let mode = parse_enum(
        text,
        "org.elasticsearch.index.mapper.SourceFieldMapper.Mode",
        &[
            ("DISABLED", SourceMode::Disabled),
            ("STORED", SourceMode::Stored),
            ("SYNTHETIC", SourceMode::Synthetic),
            ("COLUMNAR_STORED", SourceMode::ColumnarStored),
        ],
    )?;
    let strict = index_mode.is_strict_columnar();
    let supported = match strict {
        true => matches!(mode, SourceMode::Synthetic | SourceMode::ColumnarStored),
        false => mode != SourceMode::ColumnarStored,
    };
    if !supported {
        let values = if strict { "[SYNTHETIC, COLUMNAR_STORED]" } else { "[DISABLED, STORED, SYNTHETIC]" };
        return Err(EsException::illegal_argument(format!(
            "unsupported source mode [{}] for index mode [{}]; supported values: {values}",
            mode.name(),
            index_mode.name()
        )));
    }
    Ok(mode)
}

/// Mapper.SYNTHETIC_SOURCE_KEEP_INDEX_SETTING read and validated.
fn parse_source_keep(text: &str) -> Result<SourceKeepMode, EsException> {
    let keep = parse_enum(
        text,
        "org.elasticsearch.index.mapper.Mapper.SourceKeepMode",
        &[("NONE", SourceKeepMode::None), ("ARRAYS", SourceKeepMode::Arrays), ("ALL", SourceKeepMode::All)],
    )?;
    if keep == SourceKeepMode::All {
        return Err(EsException::illegal_argument(format!("{INDEX_MAPPING_SYNTHETIC_SOURCE_KEEP} can't be set to [all]")));
    }
    Ok(keep)
}

/// The index mode of settings (lenient: standard unless index.mode reads
/// as another mode).
pub fn settings_index_mode(get: &dyn Fn(&str) -> Option<String>) -> IndexMode {
    get(INDEX_MODE).and_then(|t| parse_index_mode(&t).ok()).unwrap_or(IndexMode::Standard)
}

/// IndexMode.isVectorDb of the settings' index mode
pub fn is_vectordb(get: &dyn Fn(&str) -> Option<String>) -> bool {
    matches!(settings_index_mode(get), IndexMode::VectordbDocument | IndexMode::VectordbColumnar)
}

/// IndexMode.defaultSourceMode: SYNTHETIC for the columnar modes
/// (time_series, logsdb and the strictly columnar ones), else STORED.
fn default_source_mode(mode: IndexMode) -> SourceMode {
    if mode.is_columnar() {
        SourceMode::Synthetic
    } else {
        SourceMode::Stored
    }
}

/// The source settings of an index's (valid) settings, defaults applied:
/// the mode defaults to the index mode's (IndexMode.defaultSourceMode),
/// the keep mode to arrays in a logsdb index and none in others
/// (Mapper.SYNTHETIC_SOURCE_KEEP_INDEX_SETTING), synthetic recovery to whether the mode is
/// synthetic (indices created on or after
/// USE_SYNTHETIC_SOURCE_FOR_RECOVERY_BY_DEFAULT).
pub fn source_config(get: &dyn Fn(&str) -> Option<String>) -> Result<SourceConfig, EsException> {
    let index_mode = settings_index_mode(get);
    let mode = get(INDEX_MAPPING_SOURCE_MODE)
        .map(|t| parse_source_mode(&t, index_mode))
        .transpose()?
        .unwrap_or(default_source_mode(index_mode));
    let default_keep = if index_mode == IndexMode::Logsdb { SourceKeepMode::Arrays } else { SourceKeepMode::None };
    let keep = get(INDEX_MAPPING_SYNTHETIC_SOURCE_KEEP).map(|t| parse_source_keep(&t)).transpose()?.unwrap_or(default_keep);
    let synthetic_recovery = match get(INDEX_RECOVERY_USE_SYNTHETIC_SOURCE) {
        Some(t) => parse_bool_setting(&t)?,
        // RECOVERY_USE_SYNTHETIC_SOURCE_SETTING's default
        None => mode.rebuilt(),
    };
    Ok(SourceConfig { mode, keep, synthetic_recovery })
}

/// Setting.boolSetting's parser (Booleans.parseBoolean): only `true` and
/// `false`.
pub fn parse_bool_setting(value: &str) -> Result<bool, EsException> {
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(EsException::illegal_argument(format!(
            "Failed to parse value [{value}] as only [true] or [false] are allowed."
        ))),
    }
}
/// The translog settings (translog_settings.rs) and
/// index.soft_deletes.enabled.
pub fn is_translog_setting(key: &str) -> bool {
    crate::translog_settings::TRANSLOG_SETTINGS.contains(&key) || key == crate::translog_settings::INDEX_SOFT_DELETES_ENABLED
}

/// IndexSettings.DEFAULT_REFRESH_INTERVAL
pub const DEFAULT_REFRESH_INTERVAL_MS: u64 = 1000;

/// The settings validate_create_settings takes besides the shard counts,
/// the replicas, the refresh interval, the blocks and the source settings.
fn accepted_setting(key: &str) -> bool {
    crate::index_sort::SORT_SETTINGS.contains(&key)
        || key == INDEX_AUTO_EXPAND_REPLICAS
        || key == INDEX_ROUTING_REBALANCE_ENABLE
        || key == INDEX_ROUTING_ALLOCATION_ENABLE
        || key == INDEX_MODE
        || key == INDEX_ROUTING_PATH
        || key == INDEX_DIMENSIONS
        || key == INDEX_DIMENSIONS_TSID_STRATEGY_ENABLED
        || is_search_limit(key)
        || CODEC_FORMAT_SETTINGS.contains(&key)
        || key == INDEX_CODEC
        || crate::time_series::SETTINGS.contains(&key)
        || key == INDEX_LOGSDB_ROUTE_ON_SORT_FIELDS
        || key == INDEX_SLICE_ENABLED
        || COLUMNAR_MAPPING_SETTINGS.contains(&key)
        || MAPPING_LIMIT_SETTINGS.contains(&key)
        || MAPPING_PARAM_SETTINGS.contains(&key)
        || key == INDEX_MAPPING_EXCLUDE_SOURCE_VECTORS
        || key == INDEX_PERCOLATOR_MAP_UNMAPPED_FIELDS_AS_TEXT
        || key == INDEX_DISABLE_SEQUENCE_NUMBERS
        || key == INDEX_SEQ_NO_INDEX_OPTIONS
        || METADATA_SETTINGS.contains(&key)
        || is_translog_setting(key)
        || crate::merge_scheduler::is_merge_scheduler_setting(key)
        || key == INDEX_STORE_STATS_REFRESH_INTERVAL
        || key == crate::store_type::INDEX_STORE_TYPE
        || key == INDEX_QUERY_STRING_LENIENT
        || key == INDEX_QUERY_PARSE_ALLOW_UNMAPPED_FIELDS
        || key == INDEX_HIGHLIGHT_WEIGHT_MATCHES
        || key == INDEX_REQUESTS_CACHE_ENABLE
        || key == INDEX_SEARCH_IDLE_AFTER
        || key == INDEX_PRIORITY
        || key == INDEX_LIFECYCLE_ORIGINATION_DATE
        || key == crate::time_series_provider::INDEX_LOOK_AHEAD_TIME
        || key == crate::time_series_provider::INDEX_LOOK_BACK_TIME
        || key == crate::time_series_provider::INDEX_MAPPING_COMBINE_DYNAMIC_UPDATES
        || key == crate::ingest::DEFAULT_PIPELINE_SETTING
        || key == crate::ingest::FINAL_PIPELINE_SETTING
        || is_analysis_group_setting(key)
        || crate::allocation_filters::is_filter_setting(key)
}

/// Whether this node takes an index setting at index creation (and so in
/// templates); others fail as feature_not_supported (D-0004).
pub fn is_create_index_setting(key: &str) -> bool {
    matches!(key, INDEX_NUMBER_OF_SHARDS | INDEX_NUMBER_OF_ROUTING_SHARDS | INDEX_NUMBER_OF_REPLICAS | INDEX_REFRESH_INTERVAL)
        || BLOCK_SETTINGS.contains(&key)
        || SOURCE_SETTINGS.contains(&key)
        || accepted_setting(key)
}

/// Validate the (normalized) settings of a create-index request, as
/// IndexScopedSettings.validate does: every setting is read and checked,
/// and the first failure is thrown with the others suppressed. ES visits
/// the keys in the order of a Set.copyOf (salted per JVM start); this
/// visits them in key order (DIVERGENCES D-0014). A setting outside the
/// supported set fails first, as feature_not_supported (D-0004).
pub fn validate_create_settings(settings: &BTreeMap<String, SettingRaw>) -> Result<CreateIndexSettings, EsException> {
    let mut out = CreateIndexSettings {
        number_of_shards: None,
        number_of_replicas: None,
        refresh_interval: None,
        shards: 1,
        replicas: 1,
        refresh_interval_ms: Some(DEFAULT_REFRESH_INTERVAL_MS),
        routing_shards: None,
        blocks: Vec::new(),
        source_settings: Vec::new(),
        source: SourceConfig::default(),
        sort_settings: Vec::new(),
        index_sort: Vec::new(),
        allocation_settings: Vec::new(),
        auto_expand: None,
        mode: None,
        mode_settings: Vec::new(),
        limit_settings: Vec::new(),
        codec_settings: Vec::new(),
        analysis_settings: Vec::new(),
        filter_settings: Vec::new(),
    };
    for (key, raw) in settings {
        let block = BLOCK_SETTINGS.contains(&key.as_str());
        let sort = accepted_setting(key);
        match key.as_str() {
            INDEX_NUMBER_OF_SHARDS | INDEX_NUMBER_OF_ROUTING_SHARDS => {}
            INDEX_NUMBER_OF_REPLICAS | INDEX_REFRESH_INTERVAL if *raw == SettingRaw::Null => {
                return Err(EsException::not_supported(format!("a null value for setting [{key}] is not supported yet")))
            }
            _ if (block || sort || SOURCE_SETTINGS.contains(&key.as_str())) && *raw == SettingRaw::Null => {
                return Err(EsException::not_supported(format!("a null value for setting [{key}] is not supported yet")))
            }
            INDEX_NUMBER_OF_REPLICAS | INDEX_REFRESH_INTERVAL => {}
            _ if block || sort || SOURCE_SETTINGS.contains(&key.as_str()) => {}
            other => return Err(EsException::not_supported(format!("index setting [{other}] is not supported yet"))),
        }
    }
    // Setting.get: a null value reads as the default (or the fallback
    // setting's value); number_of_shards' default is 1
    let shards_text = match settings.get(INDEX_NUMBER_OF_SHARDS) {
        Some(SettingRaw::Null) | None => None,
        Some(raw) => raw.as_text(),
    };
    let read_shards = || match &shards_text {
        Some(text) => parse_int_setting(text, 1, MAX_NUMBER_OF_SHARDS, INDEX_NUMBER_OF_SHARDS),
        None => Ok(1),
    };
    let text_of = |k: &str| settings.get(k).and_then(SettingRaw::as_text);
    // INDEX_ROUTING_PARTITION_SIZE_SETTING: an int of at least 1, 1 by default
    let read_partition = || match text_of(crate::time_series::INDEX_ROUTING_PARTITION_SIZE) {
        Some(text) => parse_int_setting(&text, 1, i32::MAX as i64, crate::time_series::INDEX_ROUTING_PARTITION_SIZE),
        None => Ok(1),
    };
    // Setting.get of index.mode, as the setting itself and every validator
    // depending on it read it: the parse, then its validator with the
    // settings it depends on (VALIDATE_WITH_SETTINGS), each read first. A
    // validator reading it repeats its failure. (Without the key: the
    // default, standard.)
    let read_mode = || -> Result<IndexMode, EsException> {
        let Some(text) = text_of(INDEX_MODE) else { return Ok(IndexMode::Standard) };
        let mode = parse_index_mode(&text)?;
        let shards = read_shards()?;
        let partition = read_partition()?;
        let get = |k: &str| text_of(k);
        crate::time_series::date_setting(crate::time_series::INDEX_TIME_SERIES_START_TIME, &get)?;
        crate::time_series::date_setting(crate::time_series::INDEX_TIME_SERIES_END_TIME, &get)?;
        if mode == IndexMode::Lookup && shards != 1 {
            return Err(EsException::illegal_argument(format!(
                "index with [lookup] mode must have [index.number_of_shards] set to 1 or unset; provided {shards}"
            )));
        }
        crate::time_series::validate_mode_settings(mode, settings, partition)?;
        Ok(mode)
    };
    let mut failures = Vec::new();
    for (key, raw) in settings {
        let mut check = || -> Result<(), EsException> {
            match key.as_str() {
                INDEX_NUMBER_OF_SHARDS => {
                    out.shards = read_shards()? as u32;
                    out.number_of_shards = shards_text.clone();
                }
                INDEX_NUMBER_OF_REPLICAS => {
                    let text = raw.as_text().expect("not null");
                    out.replicas = parse_int_setting(&text, 0, i32::MAX as i64, key)? as u32;
                    out.number_of_replicas = Some(text);
                }
                INDEX_REFRESH_INTERVAL => {
                    let text = raw.as_text().expect("not null");
                    let ms = parse_time_value(&text, key)?;
                    // AbstractAsyncTask schedules only positive intervals
                    out.refresh_interval_ms = (ms > 0).then_some(ms as u64);
                    out.refresh_interval = Some(text);
                }
                INDEX_NUMBER_OF_ROUTING_SHARDS => {
                    warn_routing_shards_deprecated();
                    // an int setting falling back to number_of_shards (its
                    // text, parsed under this key), at least 1; its validator
                    // reads number_of_shards again
                    let text = match raw {
                        SettingRaw::Null => shards_text.clone().unwrap_or_else(|| "1".into()),
                        _ => raw.as_text().expect("not null"),
                    };
                    let routing = parse_int_setting(&text, 1, i32::MAX as i64, key)? as i32;
                    let shards = read_shards()? as i32;
                    validate_routing_shards(routing, shards)?;
                    // MetadataCreateIndexService.getIndexNumberOfRoutingShards:
                    // only a value given (not null) replaces the computed one
                    if *raw != SettingRaw::Null {
                        out.routing_shards = Some(routing as u32);
                    }
                }
                k if BLOCK_SETTINGS.contains(&k) => {
                    let text = raw.as_text().expect("not null");
                    parse_bool_setting(&text)?;
                    out.blocks.push((key.clone(), text));
                }
                INDEX_MAPPING_SOURCE_MODE => {
                    let text = raw.as_text().expect("not null");
                    // its validator reads the index mode
                    parse_source_mode(&text, read_mode()?)?;
                    out.source_settings.push((key.clone(), text));
                }
                INDEX_MAPPING_SYNTHETIC_SOURCE_KEEP => {
                    let text = raw.as_text().expect("not null");
                    // the validator, with the index mode: the strictly
                    // columnar modes keep array order in .offsets instead
                    let mode = read_mode()?;
                    if parse_source_keep(&text)? != SourceKeepMode::None && mode.is_strict_columnar() {
                        return Err(EsException::illegal_argument(format!(
                            "[{INDEX_MAPPING_SYNTHETIC_SOURCE_KEEP}] is not allowed in index using [{}] index mode",
                            mode.name()
                        )));
                    }
                    out.source_settings.push((key.clone(), text));
                }
                INDEX_RECOVERY_USE_SYNTHETIC_SOURCE => {
                    let text = raw.as_text().expect("not null");
                    // its validator reads the index mode and the source mode
                    let index_mode = read_mode()?;
                    if !parse_bool_setting(&text)? {
                        // a strictly columnar mode requires synthetic recovery
                        // source (the mode printed by name())
                        if index_mode.is_strict_columnar() {
                            return Err(EsException::illegal_argument(format!(
                                "The setting [{INDEX_RECOVERY_USE_SYNTHETIC_SOURCE}] must not be false when [{INDEX_MODE}] is set to [{}].",
                                index_mode.name().to_uppercase()
                            )));
                        }
                    } else if default_source_mode(index_mode) != SourceMode::Synthetic {
                        let mode = match settings.get(INDEX_MAPPING_SOURCE_MODE).and_then(SettingRaw::as_text) {
                            Some(t) => parse_source_mode(&t, index_mode)?,
                            None => default_source_mode(index_mode),
                        };
                        if mode != SourceMode::Synthetic {
                            return Err(EsException::illegal_argument(format!(
                                "The setting [{INDEX_RECOVERY_USE_SYNTHETIC_SOURCE}] is only permitted when [{INDEX_MAPPING_SOURCE_MODE}] is set to [SYNTHETIC]. Current mode: [{}].",
                                mode.name()
                            )));
                        }
                    }
                    out.source_settings.push((key.clone(), text));
                }
                INDEX_AUTO_EXPAND_REPLICAS => {
                    let text = raw.as_text().expect("not null");
                    out.auto_expand = parse_auto_expand_replicas(&text)?;
                    out.allocation_settings.push((key.clone(), text));
                }
                INDEX_ROUTING_REBALANCE_ENABLE => {
                    let text = raw.as_text().expect("not null");
                    parse_rebalance_enable(&text)?;
                    out.allocation_settings.push((key.clone(), text));
                }
                INDEX_ROUTING_ALLOCATION_ENABLE => {
                    let text = raw.as_text().expect("not null");
                    crate::cluster_settings::parse_allocation(&text)?;
                    out.allocation_settings.push((key.clone(), text));
                }
                INDEX_MODE => {
                    let text = raw.as_text().expect("not null");
                    // the validator, with the settings it depends on
                    read_mode()?;
                    out.mode = Some(text);
                }
                // Setting.stringListSetting: no parse failure
                INDEX_ROUTING_PATH | INDEX_DIMENSIONS => out.mode_settings.push((key.clone(), raw.clone())),
                INDEX_DIMENSIONS_TSID_STRATEGY_ENABLED => {
                    parse_bool_setting(&raw.as_text().expect("not null"))?;
                    out.mode_settings.push((key.clone(), raw.clone()));
                }
                k if k == crate::time_series::INDEX_TIME_SERIES_START_TIME => {
                    crate::time_series::parse_date_setting(k, &raw.as_text().expect("not null"))?;
                    out.mode_settings.push((key.clone(), raw.clone()));
                }
                k if k == crate::time_series::INDEX_TIME_SERIES_END_TIME => {
                    let end = crate::time_series::parse_date_setting(k, &raw.as_text().expect("not null"))?;
                    // the validator, which reads the start time
                    crate::time_series::validate_end_time(end, &|k| text_of(k))?;
                    out.mode_settings.push((key.clone(), raw.clone()));
                }
                k if k == crate::time_series::INDEX_TIME_SERIES_TEMPORALITY_FIELD => {
                    out.mode_settings.push((key.clone(), raw.clone()));
                }
                k if k == crate::time_series::INDEX_MAPPING_SYNTHETIC_ID => {
                    // the validator, with the index mode and the codec as given
                    if parse_bool_setting(&raw.as_text().expect("not null"))? {
                        let codec = text_of(INDEX_CODEC).unwrap_or_else(|| "default".into());
                        crate::time_series::validate_synthetic_id(read_mode()?, &codec)?;
                    }
                    out.mode_settings.push((key.clone(), raw.clone()));
                }
                k if k == crate::time_series::INDEX_ROUTING_PARTITION_SIZE => {
                    read_partition()?;
                    out.mode_settings.push((key.clone(), raw.clone()));
                }
                INDEX_LOGSDB_ROUTE_ON_SORT_FIELDS => {
                    parse_bool_setting(&raw.as_text().expect("not null"))?;
                    out.mode_settings.push((key.clone(), raw.clone()));
                }
                INDEX_SLICE_ENABLED => {
                    let text = raw.as_text().expect("not null");
                    validate_slice_with_mode(validate_slice_enabled(&text)?, read_mode()?)?;
                    out.limit_settings.push((key.clone(), text));
                }
                k if COLUMNAR_MAPPING_SETTINGS.contains(&k) => {
                    validate_columnar_mapping_setting(k, &raw.as_text().expect("not null"), read_mode()?)?;
                    out.mode_settings.push((key.clone(), raw.clone()));
                }
                k if is_search_limit(k) => {
                    let text = raw.as_text().expect("not null");
                    parse_search_limit(k, &text)?;
                    out.limit_settings.push((key.clone(), text));
                }
                k if MAPPING_LIMIT_SETTINGS.contains(&k) => {
                    let text = raw.as_text().expect("not null");
                    parse_mapping_limit(k, &text)?;
                    out.limit_settings.push((key.clone(), text));
                }
                k if MAPPING_PARAM_SETTINGS.contains(&k) => {
                    let text = raw.as_text().expect("not null");
                    parse_mapping_param(k, &text)?;
                    out.limit_settings.push((key.clone(), text));
                }
                INDEX_MAPPING_EXCLUDE_SOURCE_VECTORS | INDEX_PERCOLATOR_MAP_UNMAPPED_FIELDS_AS_TEXT => {
                    let text = raw.as_text().expect("not null");
                    parse_bool_setting(&text)?;
                    out.limit_settings.push((key.clone(), text));
                }
                INDEX_DISABLE_SEQUENCE_NUMBERS => {
                    let text = raw.as_text().expect("not null");
                    // the validator, with the index's creation version (this
                    // node's, past DISABLE_SEQUENCE_NUMBERS) and
                    // index.seq_no.index_options: sequence numbers cannot be
                    // trimmed from points
                    if parse_bool_setting(&text)? && !seq_no_doc_values_only(&|k| text_of(k))? {
                        return Err(EsException::illegal_argument(format!(
                            "The setting [{INDEX_DISABLE_SEQUENCE_NUMBERS}] is only permitted when [{INDEX_SEQ_NO_INDEX_OPTIONS}] is set to [DOC_VALUES_ONLY]. Current value: [POINTS_AND_DOC_VALUES]."
                        )));
                    }
                    out.limit_settings.push((key.clone(), text));
                }
                // Setting.enumSetting
                INDEX_SEQ_NO_INDEX_OPTIONS => {
                    let text = raw.as_text().expect("not null");
                    seq_no_doc_values_only(&|k| if k == INDEX_SEQ_NO_INDEX_OPTIONS { Some(text.clone()) } else { None })?;
                    out.limit_settings.push((key.clone(), text));
                }
                k if is_translog_setting(k) => {
                    let text = raw.as_text().expect("not null");
                    crate::translog_settings::validate_setting(k, &text)?;
                    out.limit_settings.push((key.clone(), text));
                }
                k if crate::merge_scheduler::is_merge_scheduler_setting(k) => {
                    let text = raw.as_text().expect("not null");
                    crate::merge_scheduler::validate_setting(k, &text)?;
                    out.limit_settings.push((key.clone(), text));
                }
                INDEX_STORE_STATS_REFRESH_INTERVAL => {
                    let text = raw.as_text().expect("not null");
                    parse_time_value(&text, INDEX_STORE_STATS_REFRESH_INTERVAL)?;
                    out.limit_settings.push((key.clone(), text));
                }
                // Setting.simpleString: any text (getDirectoryFactory
                // checks it when the index service is built)
                crate::store_type::INDEX_STORE_TYPE => {
                    out.limit_settings.push((key.clone(), raw.as_text().expect("not null")));
                }
                INDEX_QUERY_STRING_LENIENT
                | INDEX_QUERY_PARSE_ALLOW_UNMAPPED_FIELDS
                | INDEX_HIGHLIGHT_WEIGHT_MATCHES
                | INDEX_REQUESTS_CACHE_ENABLE => {
                    let text = raw.as_text().expect("not null");
                    parse_bool_setting(&text)?;
                    out.limit_settings.push((key.clone(), text));
                }
                INDEX_SEARCH_IDLE_AFTER => {
                    let text = raw.as_text().expect("not null");
                    parse_search_idle_after(&text)?;
                    out.limit_settings.push((key.clone(), text));
                }
                INDEX_PRIORITY => {
                    let text = raw.as_text().expect("not null");
                    parse_index_priority(&text)?;
                    out.limit_settings.push((key.clone(), text));
                }
                INDEX_LIFECYCLE_ORIGINATION_DATE => {
                    let text = raw.as_text().expect("not null");
                    parse_lifecycle_origination_date(&text)?;
                    out.limit_settings.push((key.clone(), text));
                }
                // DataStreamsPlugin.LOOK_AHEAD_TIME, LOOK_BACK_TIME
                crate::time_series_provider::INDEX_LOOK_AHEAD_TIME | crate::time_series_provider::INDEX_LOOK_BACK_TIME => {
                    let text = raw.as_text().expect("not null");
                    crate::time_series_provider::parse_look_time(key, &text)?;
                    out.limit_settings.push((key.clone(), text));
                }
                // MapperService.INDEX_MAPPING_COMBINE_DYNAMIC_UPDATES_SETTING
                crate::time_series_provider::INDEX_MAPPING_COMBINE_DYNAMIC_UPDATES => {
                    let text = raw.as_text().expect("not null");
                    parse_bool_setting(&text)?;
                    out.limit_settings.push((key.clone(), text));
                }
                // IndexSettings.DEFAULT_PIPELINE, FINAL_PIPELINE:
                // Setting.simpleString, any text
                crate::ingest::DEFAULT_PIPELINE_SETTING | crate::ingest::FINAL_PIPELINE_SETTING => {
                    let text = raw.as_text().expect("not null");
                    out.limit_settings.push((key.clone(), text));
                }
                k if METADATA_SETTINGS.contains(&k) => {
                    let text = raw.as_text().expect("not null");
                    parse_metadata_setting(k, &text)?;
                    out.limit_settings.push((key.clone(), text));
                }
                k if CODEC_FORMAT_SETTINGS.contains(&k) => {
                    let text = raw.as_text().expect("not null");
                    parse_bool_setting(&text)?;
                    out.codec_settings.push((key.clone(), text));
                }
                INDEX_CODEC => {
                    let text = raw.as_text().expect("not null");
                    parse_codec(&text)?;
                    out.codec_settings.push((key.clone(), text));
                }
                k if crate::index_sort::SORT_SETTINGS.contains(&k) => {
                    crate::index_sort::validate_sort_setting(k, raw_setting(raw).expect("not null"))?;
                    out.sort_settings.push((key.clone(), raw.clone()));
                }
                // a group setting: its components validate as the index's
                // analyzers and similarities are built
                k if is_analysis_group_setting(k) => out.analysis_settings.push((key.clone(), raw.clone())),
                k if crate::allocation_filters::is_filter_setting(k) => {
                    let values = match raw {
                        SettingRaw::List(l) => l.clone(),
                        other => crate::allocation_filters::list_value(&SettingValue::Str(other.as_text().unwrap_or_default())),
                    };
                    crate::allocation_filters::validate_ip_value(k, &values)?;
                    out.filter_settings.push((key.clone(), raw.clone()));
                }
                _ => unreachable!("checked above"),
            }
            Ok(())
        };
        if let Err(e) = check() {
            failures.push(e);
        }
    }
    if let Some(e) = EsException::first_suppressing_others(failures) {
        return Err(e);
    }
    // standard and lookup behave alike here (IndexModeSettingsProvider
    // gives a lookup index the one shard it may have); time_series and
    // logsdb change the mapping, the codec, the sort and the source, the
    // strictly columnar modes their mappers too
    if let Some(text) = &out.mode {
        parse_index_mode(text)?;
    }
    // the IndexSettings the index service is made with: IndexSettings.MODE
    // first, whose validator (the standard mode's included) reads the
    // routing path
    let mode = out.mode.as_deref().map(index_mode_from_string).transpose()?.unwrap_or(IndexMode::Standard);
    if mode != IndexMode::TimeSeries {
        if let Some(raw) = settings.get(INDEX_ROUTING_PATH) {
            // IndexMode.validateWithOtherSettings: logsdb and
            // logsdb_columnar take a routing path when routed on their
            // sort fields (index.logsdb.route_on_sort_fields; its documents
            // route by the path: IndexRouting.ExtractFromSource
            // .ForRoutingPath), the other modes never
            // (validateRoutingPathSettings)
            let on_sort_fields = match settings.get(INDEX_LOGSDB_ROUTE_ON_SORT_FIELDS).and_then(SettingRaw::as_text) {
                Some(text) => parse_bool_setting(&text)?,
                None => false,
            };
            let takes_path = matches!(mode, IndexMode::Logsdb | IndexMode::LogsdbColumnar) && on_sort_fields;
            if !takes_path && !crate::time_series::routing_paths(Some(raw)).is_empty() {
                return Err(EsException::illegal_argument(format!(
                    "[{INDEX_ROUTING_PATH}] requires [{INDEX_MODE}=time_series]"
                )));
            }
            // IndexSettings builds the index's IndexRouting: the
            // ExtractFromSource a routing path gives takes no partitions
            if !crate::time_series::routing_paths(Some(raw)).is_empty() && out.routing_partition_size() != 1 {
                return Err(EsException::illegal_argument("routing_partition_size is incompatible with routing_path"));
            }
        }
    }
    // a time_series index sorts by _tsid and @timestamp (the sort settings
    // given must be those defaults)
    out.index_sort = crate::index_sort::sort_specs(&|k| settings.get(k).and_then(raw_setting))?;
    out.source = source_config(&|k| settings.get(k).and_then(SettingRaw::as_text))?;
    // an explicit null leaves the metadata builder without a shard count
    // (sic: a 500, once the settings validated)
    if settings.get(INDEX_NUMBER_OF_SHARDS) == Some(&SettingRaw::Null) {
        return Err(EsException {
            status: 500,
            ..EsException::java("illegal_state_exception", "you must set the number of shards before setting/reading primary terms")
        });
    }
    Ok(out)
}

/// IndexMetadata.getRoutingFactor
/// Property.DeprecatedWarning of index.number_of_routing_shards:
/// Setting.get warns (checkDeprecation) before it parses.
pub fn warn_routing_shards_deprecated() {
    es_data::header_warning::add_warning(&format!(
        "[{INDEX_NUMBER_OF_ROUTING_SHARDS}] setting was deprecated in Elasticsearch and will be removed in a \
         future release. See the deprecation documentation for the next major version."
    ));
}

/// The validator of index.number_of_routing_shards over an index's
/// settings: at least the number of shards, of which it is a multiple.
pub fn validate_routing_shards(routing: i32, shards: i32) -> Result<(), EsException> {
    if routing < shards {
        return Err(EsException::illegal_argument(format!(
            "index.number_of_routing_shards [{routing}] must be >= index.number_of_shards [{shards}]"
        )));
    }
    routing_factor(shards, routing).map(|_| ())
}

pub fn routing_factor(source_shards: i32, target_shards: i32) -> Result<i32, EsException> {
    if source_shards < target_shards {
        let factor = target_shards / source_shards;
        if factor * source_shards != target_shards || factor <= 1 {
            return Err(EsException::illegal_argument(format!(
                "the number of source shards [{source_shards}] must be a factor of [{target_shards}]"
            )));
        }
        Ok(factor)
    } else if source_shards > target_shards {
        let factor = source_shards / target_shards;
        if factor * target_shards != source_shards || factor <= 1 {
            return Err(EsException::illegal_argument(format!(
                "the number of source shards [{source_shards}] must be a multiple of [{target_shards}]"
            )));
        }
        Ok(factor)
    } else {
        Ok(1)
    }
}

/// ActiveShardCount.parseString of a present value: -1 = ALL ("all" only;
/// ActiveShardCount.from refuses every negative number, -1 included).
pub fn parse_active_shard_count(s: &str) -> Result<i32, EsException> {
    if s == "all" {
        return Ok(-1);
    }
    let v = match java_parse_integer(s) {
        Some(v) if (i32::MIN as i128..=i32::MAX as i128).contains(&v) => v as i32,
        _ => {
            return Err(EsException::illegal_argument(format!("cannot parse ActiveShardCount[{s}]")).with_cause(number_format(s)))
        }
    };
    if v < 0 {
        return Err(EsException::illegal_argument("shard count cannot be a negative value"));
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn search_idle_after_is_a_time_of_at_least_zero() {
        assert_eq!(parse_search_idle_after("24h"), Ok(86_400_000));
        assert_eq!(parse_search_idle_after("0ms"), Ok(0));
        let e = parse_search_idle_after("-1").unwrap_err();
        assert_eq!(e.reason, "failed to parse value [-1] for setting [index.search.idle.after], must be >= [0m]");
        let get = |k: &str| (k == INDEX_SEARCH_IDLE_AFTER).then(|| "2s".to_string());
        assert_eq!(search_idle_after(&get), std::time::Duration::from_secs(2));
        assert_eq!(search_idle_after(&|_| None), std::time::Duration::from_secs(30));
    }

    #[test]
    fn slice_enabled_is_refused_with_the_feature_flag_off() {
        assert_eq!(validate_slice_enabled_with("false", false), Ok(false));
        assert_eq!(validate_slice_enabled_with("true", true), Ok(true));
        assert_eq!(
            validate_slice_with_mode(true, IndexMode::TimeSeries).unwrap_err().reason,
            "The setting [index.slice.enabled] cannot be used with [index.mode=time_series]."
        );
        assert_eq!(validate_slice_with_mode(true, IndexMode::Logsdb), Ok(()));
        assert_eq!(
            validate_slice_enabled_with("true", false).unwrap_err().reason,
            "unknown setting [index.slice.enabled] please check that any required plugins are installed, \
             or check the breaking changes documentation for removed settings"
        );
        assert_eq!(
            validate_slice_enabled_with("yes", true).unwrap_err().reason,
            "Failed to parse value [yes] as only [true] or [false] are allowed."
        );
        assert!(is_create_index_setting(INDEX_SLICE_ENABLED));
    }

    #[test]
    fn auto_expand_replicas_parse_as_elasticsearch_does() {
        assert_eq!(parse_auto_expand_replicas("false"), Ok(None));
        assert_eq!(parse_auto_expand_replicas("0-all"), Ok(Some(AutoExpandReplicas { min: 0, max: i32::MAX })));
        let e = parse_auto_expand_replicas("true").unwrap_err();
        assert_eq!(e.reason, "failed to parse [index.auto_expand_replicas] from value: [true] at index -1");
        let e = parse_auto_expand_replicas("a-1").unwrap_err();
        assert_eq!(e.reason, "failed to parse [index.auto_expand_replicas] from value: [a-1] at index 1");
        assert_eq!(e.caused_by.unwrap().reason, "For input string: \"a\"");
        let e = parse_auto_expand_replicas("1--2").unwrap_err();
        assert_eq!(e.reason, "[index.auto_expand_replicas] minReplicas must be =< maxReplicas but wasn't 1 > -2");
        let ae = parse_auto_expand_replicas("0-1").unwrap().unwrap();
        assert_eq!((ae.desired_replicas(1), ae.desired_replicas(5)), (0, 1));
        assert_eq!(parse_auto_expand_replicas("1-all").unwrap().unwrap().desired_replicas(1), 1);
    }

    #[test]
    fn create_settings_collect_every_failure() {
        let flat = |pairs: &[(&str, Option<&str>)]| -> BTreeMap<String, SettingRaw> {
            pairs
                .iter()
                .map(|(k, v)| (format!("index.{k}"), v.map(|s| SettingRaw::Str(s.into())).unwrap_or(SettingRaw::Null)))
                .collect()
        };
        let ok = validate_create_settings(&flat(&[("number_of_shards", Some("5")), ("number_of_routing_shards", Some("10"))])).unwrap();
        assert_eq!((ok.shards, ok.routing_shards), (5, Some(10)));
        // null: the shard count's value, and no explicit routing shards
        let ok = validate_create_settings(&flat(&[("number_of_shards", Some("4")), ("number_of_routing_shards", None)])).unwrap();
        assert_eq!(ok.routing_shards, None);
        let e = validate_create_settings(&flat(&[("number_of_shards", Some("5")), ("number_of_routing_shards", Some("7"))])).unwrap_err();
        assert_eq!(e.reason, "the number of source shards [5] must be a factor of [7]");
        let e = validate_create_settings(&flat(&[("number_of_shards", Some("5")), ("number_of_routing_shards", Some("3"))])).unwrap_err();
        assert_eq!(e.reason, "index.number_of_routing_shards [3] must be >= index.number_of_shards [5]");
        // every failure is collected: the first, with the others suppressed
        let e = validate_create_settings(&flat(&[("number_of_replicas", Some("x")), ("refresh_interval", Some("z"))])).unwrap_err();
        assert_eq!(e.reason, "Failed to parse value [x] for setting [index.number_of_replicas]");
        assert_eq!(e.suppressed.len(), 1);
        assert_eq!(
            e.suppressed[0].reason,
            "failed to parse setting [index.refresh_interval] with value [z] as a time value: unit is missing or unrecognized"
        );
        // the routing setting reads the shard count again
        let e = validate_create_settings(&flat(&[("number_of_shards", Some("x")), ("number_of_routing_shards", None)])).unwrap_err();
        assert_eq!(e.reason, "Failed to parse value [x] for setting [index.number_of_routing_shards]");
        assert_eq!(e.suppressed[0].reason, "Failed to parse value [x] for setting [index.number_of_shards]");
        // a null shard count fails only once the settings validated
        let e = validate_create_settings(&flat(&[("number_of_shards", None), ("number_of_replicas", Some("x"))])).unwrap_err();
        assert_eq!(e.error_type, "illegal_argument_exception");
        let e = validate_create_settings(&flat(&[("number_of_shards", None)])).unwrap_err();
        assert_eq!(e.status, 500);
    }

    #[test]
    fn search_limits_read_as_elasticsearch_does() {
        let settings: BTreeMap<String, String> =
            [("index.max_result_window".to_string(), "50".to_string())].into_iter().collect();
        let get = |k: &str| settings.get(k).cloned();
        assert_eq!(search_limit(&get, INDEX_MAX_RESULT_WINDOW), 50);
        // the rescore window falls back to the result window
        assert_eq!(search_limit(&get, INDEX_MAX_RESCORE_WINDOW), 50);
        assert_eq!(search_limit(&get, INDEX_MAX_TERMS_COUNT), 65_536);
        assert_eq!(
            parse_search_limit(INDEX_MAX_RESULT_WINDOW, "0").unwrap_err().reason,
            "Failed to parse value [0] for setting [index.max_result_window] must be >= 1"
        );
        assert!(parse_search_limit("index.max_script_fields", "0").is_ok());
        // Setting.parseInt reads a long, then checks the int bounds
        let e = parse_search_limit(INDEX_MAX_TERMS_COUNT, "2147483648").unwrap_err();
        assert_eq!(e.reason, "Failed to parse value [2147483648] for setting [index.max_terms_count] must be <= 2147483647");
    }

    #[test]
    fn parameter_defaults_follow_the_settings_and_the_mode() {
        let defaults = |pairs: &[(&str, &str)]| {
            let settings: BTreeMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            param_defaults(&|k: &str| settings.get(k).cloned())
        };
        let d = defaults(&[]).unwrap();
        assert_eq!((d.ignore_malformed, d.coerce, d.ignore_above), (false, true, i32::MAX));
        // logsdb indices of this version ignore malformed and long values
        let d = defaults(&[(INDEX_MODE, "logsdb")]).unwrap();
        assert_eq!((d.ignore_malformed, d.coerce, d.ignore_above), (true, true, 8191));
        let d = defaults(&[(INDEX_MODE, "logsdb"), ("index.version.created", "8513000")]).unwrap();
        assert_eq!((d.ignore_malformed, d.ignore_above), (false, i32::MAX));
        let d = defaults(&[(INDEX_MODE, "time_series"), (INDEX_MAPPING_IGNORE_ABOVE, "7"), (INDEX_MAPPING_COERCE, "false")]).unwrap();
        assert_eq!((d.ignore_malformed, d.coerce, d.ignore_above), (false, false, 7));
        assert_eq!(
            parse_mapping_param(INDEX_MAPPING_IGNORE_ABOVE, "-1").unwrap_err().reason,
            "Failed to parse value [-1] for setting [index.mapping.ignore_above] must be >= 0"
        );
        assert!(parse_mapping_param(INDEX_MAPPING_IGNORE_MALFORMED, "yes").is_err());
    }

    #[test]
    fn index_mode_reads_as_elasticsearch_does() {
        let flat = |pairs: &[(&str, &str)]| -> BTreeMap<String, SettingRaw> {
            pairs.iter().map(|(k, v)| (format!("index.{k}"), SettingRaw::Str((*v).into()))).collect()
        };
        let ok = validate_create_settings(&flat(&[("mode", "LookUp")])).unwrap();
        assert_eq!((ok.shards, ok.mode.as_deref()), (1, Some("LookUp")));
        assert!(validate_create_settings(&flat(&[("mode", "standard"), ("number_of_shards", "3")])).is_ok());
        let e = validate_create_settings(&flat(&[("mode", "lookup"), ("number_of_shards", "2")])).unwrap_err();
        assert_eq!(e.reason, "index with [lookup] mode must have [index.number_of_shards] set to 1 or unset; provided 2");
        // the request's settings are validated before any settings provider
        // reads the mode
        let e = validate_create_settings(&flat(&[("mode", "x"), ("number_of_replicas", "y")])).unwrap_err();
        assert_eq!(e.reason, "No enum constant org.elasticsearch.index.IndexMode.X");
        assert_eq!(e.suppressed.len(), 1);
        assert_eq!(
            index_mode_from_string("Bad").unwrap_err().reason,
            "[Bad] is an invalid index mode, valid modes are: \
             [standard,time_series,logsdb,lookup,columnar,logsdb_columnar,vectordb_document,vectordb_columnar]"
        );
        let e = validate_create_settings(&flat(&[("mode", "time_series")])).unwrap_err();
        assert_eq!(e.reason, "[index.mode=time_series] requires a non-empty [index.routing_path]");
        let ok = validate_create_settings(&flat(&[("mode", "time_series"), ("routing_path", "m")])).unwrap();
        assert_eq!(ok.source.mode, SourceMode::Synthetic);
        // TIME_SERIES_SORT: _tsid ascending, @timestamp descending (max)
        let sort: Vec<(&str, bool, bool)> = ok.index_sort.iter().map(|s| (s.field.as_str(), s.reverse, s.max)).collect();
        assert_eq!(sort, [("_tsid", false, false), ("@timestamp", true, true)]);
        let e = validate_create_settings(&flat(&[("mode", "time_series"), ("routing_path", "m"), ("routing_partition_size", "2")]))
            .unwrap_err();
        assert_eq!(e.reason, "[index.mode=time_series] is incompatible with [index.routing_partition_size]");
        // logsdb: synthetic source keeping arrays, TIMESTAMP_SORT
        let ok = validate_create_settings(&flat(&[("mode", "logsdb")])).unwrap();
        assert_eq!((ok.source.mode, ok.source.keep), (SourceMode::Synthetic, SourceKeepMode::Arrays));
        let sort: Vec<(&str, bool, bool, bool)> =
            ok.index_sort.iter().map(|s| (s.field.as_str(), s.reverse, s.max, s.missing_first)).collect();
        assert_eq!(sort, [("@timestamp", true, true, false)]);
        let ok = validate_create_settings(&flat(&[("mode", "logsdb"), ("sort.field", "host.name")])).unwrap();
        assert_eq!(ok.index_sort.len(), 1);
        let e = validate_create_settings(&flat(&[("mode", "logsdb"), ("sort.order", "desc")])).unwrap_err();
        assert_eq!(e.reason, "setting [index.sort.order] requires [index.sort.field] to be configured");
        // a logsdb index takes a routing path only when routed on its sort
        // fields, and then no routing partitions
        let e = validate_create_settings(&flat(&[("mode", "logsdb"), ("routing_path", "foo")])).unwrap_err();
        assert_eq!(e.reason, "[index.routing_path] requires [index.mode=time_series]");
        let ok = validate_create_settings(&flat(&[("mode", "logsdb"), ("routing_path", "foo"), ("logsdb.route_on_sort_fields", "true")]))
            .unwrap();
        assert_eq!(ok.mode.as_deref(), Some("logsdb"));
        let e = validate_create_settings(&flat(&[
            ("mode", "logsdb"),
            ("routing_path", "foo"),
            ("logsdb.route_on_sort_fields", "true"),
            ("routing_partition_size", "2"),
            ("number_of_shards", "4"),
        ]))
        .unwrap_err();
        assert_eq!(e.reason, "routing_partition_size is incompatible with routing_path");
        let e = validate_create_settings(&flat(&[("mode", "columnar"), ("routing_path", "foo"), ("logsdb.route_on_sort_fields", "true")]))
            .unwrap_err();
        assert_eq!(e.reason, "[index.routing_path] requires [index.mode=time_series]");
        // the strictly columnar modes: synthetic source keeping nothing,
        // their own mapping settings
        let ok = validate_create_settings(&flat(&[("mode", "columnar"), ("mapping.doc_values.on_failure", "ignore")])).unwrap();
        assert_eq!((ok.source.mode, ok.source.keep), (SourceMode::Synthetic, SourceKeepMode::None));
        let e = validate_create_settings(&flat(&[("mode", "columnar"), ("mapping.synthetic_source_keep", "arrays")])).unwrap_err();
        assert_eq!(e.reason, "[index.mapping.synthetic_source_keep] is not allowed in index using [columnar] index mode");
        let e = validate_create_settings(&flat(&[("mode", "columnar"), ("routing_path", "foo")])).unwrap_err();
        assert_eq!(e.reason, "[index.routing_path] requires [index.mode=time_series]");
        let ok = validate_create_settings(&flat(&[("mode", "vectordb_columnar")])).unwrap();
        assert_eq!(ok.source.mode, SourceMode::Synthetic);
        let e = validate_create_settings(&flat(&[("mode", "vectordb_columnar"), ("routing_path", "foo")])).unwrap_err();
        assert_eq!(e.reason, "[index.routing_path] requires [index.mode=time_series]");
        // the standard mode's validator, with or without index.mode
        for pairs in [&[("routing_path", "foo")][..], &[("routing_path", "foo"), ("mode", "standard")][..]] {
            let e = validate_create_settings(&flat(pairs)).unwrap_err();
            assert_eq!(e.reason, "[index.routing_path] requires [index.mode=time_series]");
        }
    }

    #[test]
    fn time_values_parse_like_elasticsearch() {
        assert_eq!(parse_time_value("1s", "k").unwrap(), 1000);
        assert_eq!(parse_time_value(" 2M ", "k").unwrap_err().reason,
            "failed to parse setting [k] with value [ 2M ] as a time value: unit is missing or unrecognized");
        assert_eq!(parse_time_value("5m", "k").unwrap(), 300_000);
        assert_eq!(parse_time_value("-1", "k").unwrap(), -1);
        assert_eq!(parse_time_value("-001", "k").unwrap(), -1);
        assert_eq!(parse_time_value("000", "k").unwrap(), 0);
        assert_eq!(parse_time_value("1500micros", "k").unwrap(), 1);
        let e = parse_time_value("-5s", "index.refresh_interval").unwrap_err();
        assert_eq!(e.reason, "failed to parse setting [index.refresh_interval] with value [-5s] as a time value: negative durations are not supported");
        let e = parse_time_value("1.5S", "k").unwrap_err();
        assert_eq!(e.reason, "failed to parse [1.5S], fractional time values are not supported");
        assert_eq!(e.caused_by.unwrap().reason, "For input string: \"1.5\"");
        assert_eq!(parse_time_value("xs", "k").unwrap_err().reason, "failed to parse [xs]");
        assert!(parse_time_value("-2", "k").unwrap_err().reason.ends_with("unit is missing or unrecognized"));
    }

    #[test]
    fn time_values_print_like_elasticsearch() {
        let printed = |v: &str| time_value_string(v, "timeout").unwrap();
        assert_eq!(printed("1m"), "1m");
        assert_eq!(printed("60s"), "1m");
        assert_eq!(printed("90s"), "1.5m");
        assert_eq!(printed("1000ms"), "1s");
        assert_eq!(printed("1500ms"), "1.5s");
        assert_eq!(printed("1450ms"), "1.4s");
        assert_eq!(printed("1999ms"), "1.9s");
        assert_eq!(printed("100ms"), "100ms");
        assert_eq!(printed("1500micros"), "1.5ms");
        assert_eq!(printed("999nanos"), "999nanos");
        assert_eq!(printed("36h"), "1.5d");
        assert_eq!(printed("0"), "0s");
        assert_eq!(printed("0ms"), "0s");
        assert_eq!(printed("-1"), "-1");
        assert_eq!(printed("-1s"), "-1");
        assert_eq!(printed("100000d"), "100000d");
        // the nanoseconds saturate at Long.MAX_VALUE
        assert_eq!(printed("100000000d"), "106751.9d");
    }

    #[test]
    fn create_settings_follow_elasticsearch() {
        let flat = |v: Value| normalize_index_prefix(flatten_settings(v.as_object().unwrap()).unwrap());
        let s = validate_create_settings(&flat(json!({"index": {"number_of_replicas": 0}, "refresh_interval": "-1"}))).unwrap();
        assert_eq!((s.replicas, s.refresh_interval_ms, s.number_of_replicas.as_deref()), (0, None, Some("0")));
        let e = validate_create_settings(&flat(json!({"number_of_shards": "abc"}))).unwrap_err();
        assert_eq!(e.reason, "Failed to parse value [abc] for setting [index.number_of_shards]");
        let e = validate_create_settings(&flat(json!({"number_of_shards": 99999999999i64}))).unwrap_err();
        assert_eq!(e.reason, "Failed to parse value [99999999999] for setting [index.number_of_shards] must be <= 1024");
        let e = validate_create_settings(&flat(json!({"index.number_of_shards": [1, 2]}))).unwrap_err();
        assert_eq!(e.reason, "Failed to parse value [[1, 2]] for setting [index.number_of_shards]");
        assert_eq!(validate_create_settings(&flat(json!({"number_of_shards": 2}))).unwrap().number_of_shards.as_deref(), Some("2"));
        let e = validate_create_settings(&flat(json!({"number_of_shards": 0}))).unwrap_err();
        assert_eq!(e.reason, "Failed to parse value [0] for setting [index.number_of_shards] must be >= 1");
        assert_eq!(validate_create_settings(&flat(json!({"number_of_shards": null}))).unwrap_err().status, 500);
        assert_eq!(validate_create_settings(&flat(json!({"index": {"foo": 1}}))).unwrap_err().error_type, "feature_not_supported");
        assert_eq!(parse_active_shard_count("x").unwrap_err().reason, "cannot parse ActiveShardCount[x]");
        assert_eq!(parse_active_shard_count("all").unwrap(), -1);
    }

    #[test]
    fn doc_values_format_settings_pick_the_tsdb_block_shift() {
        let flat = |v: Value| normalize_index_prefix(flatten_settings(v.as_object().unwrap()).unwrap());
        let s = validate_create_settings(&flat(json!({"use_time_series_doc_values_format": true}))).unwrap();
        assert_eq!(s.codec_settings, [(INDEX_USE_TIME_SERIES_DOC_VALUES_FORMAT.to_string(), "true".to_string())]);
        let e = validate_create_settings(&flat(json!({"use_time_series_doc_values_format": "yes"}))).unwrap_err();
        assert_eq!(e.reason, "Failed to parse value [yes] as only [true] or [false] are allowed.");
        let pick = |pairs: &[(&str, &str)]| {
            let pairs: Vec<(String, String)> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            tsdb_doc_values(&|k| pairs.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone())).unwrap()
        };
        assert_eq!(pick(&[]), None);
        let shifts = |p: Option<es_codec::tsdb_dv_writer::TsdbFormat>| p.map(|f| (f.numeric_block_shift, f.large_binary_block));
        assert_eq!(shifts(pick(&[(INDEX_USE_TIME_SERIES_DOC_VALUES_FORMAT, "true")])), Some((7, true)));
        assert_eq!(
            shifts(pick(&[(INDEX_USE_TIME_SERIES_DOC_VALUES_FORMAT, "true"), (INDEX_USE_TIME_SERIES_DOC_VALUES_FORMAT_LARGE_BLOCK_SIZE, "true")])),
            Some((9, true))
        );
        assert_eq!(
            shifts(pick(&[
                (INDEX_USE_TIME_SERIES_DOC_VALUES_FORMAT, "true"),
                (INDEX_USE_TIME_SERIES_DOC_VALUES_FORMAT_LARGE_BINARY_BLOCK_SIZE, "false")
            ])),
            Some((7, false))
        );
        assert_eq!(pick(&[(INDEX_USE_TIME_SERIES_DOC_VALUES_FORMAT, "true"), (INDEX_TIME_SERIES_ES87TSDB_CODEC_ENABLED, "false")]), None);
        // time_series: ES95, large numeric blocks, the _tsid partitions
        use es_codec::tsdb_dv_writer::TsdbVariant;
        let ts = pick(&[(INDEX_MODE, "time_series")]).unwrap();
        assert_eq!((ts.variant, ts.numeric_block_shift, ts.prefix_partitions), (TsdbVariant::Es95, 9, true));
        let es819 = pick(&[(INDEX_MODE, "time_series"), (INDEX_TIME_SERIES_ES95_CODEC_ENABLED, "false")]).unwrap();
        assert_eq!(es819.variant, TsdbVariant::Es819);
        assert_eq!(pick(&[(INDEX_USE_TIME_SERIES_DOC_VALUES_FORMAT, "true")]).unwrap().variant, TsdbVariant::Es819);
    }

    #[test]
    fn time_series_indices_default_to_a_synthetic_id() {
        let on = |pairs: &[(&str, &str)]| {
            let pairs: Vec<(String, String)> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            synthetic_id(&|k| pairs.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone())).unwrap().is_some()
        };
        assert!(!on(&[]));
        assert!(on(&[(INDEX_MODE, "time_series")]));
        assert!(on(&[(INDEX_MODE, "time_series"), (INDEX_CODEC, "best_compression")]));
        assert!(!on(&[(INDEX_MODE, "time_series"), (crate::time_series::INDEX_MAPPING_SYNTHETIC_ID, "false")]));
    }

    #[test]
    fn codec_setting_chooses_the_stored_fields_mode() {
        assert_eq!(parse_codec("best_compression").unwrap(), true);
        assert_eq!(parse_codec("legacy_default").unwrap(), false);
        assert_eq!(parse_codec("Lucene104").unwrap_err().error_type, "feature_not_supported");
        assert_eq!(parse_codec("legacy_best_compression").unwrap_err().error_type, "feature_not_supported");
        let e = parse_codec("zip").unwrap_err();
        assert_eq!(e.reason, "unknown value for [index.codec] must be one of [default, best_compression] but was: zip");
        let flat = |v: Value| normalize_index_prefix(flatten_settings(v.as_object().unwrap()).unwrap());
        let s = validate_create_settings(&flat(json!({"codec": "best_compression"}))).unwrap();
        assert_eq!(s.codec_settings, [(INDEX_CODEC.to_string(), "best_compression".to_string())]);
        let get = |k: &str| (k == INDEX_CODEC).then(|| "best_compression".to_string());
        assert!(codec_options(&get).unwrap().zstd_stored_fields);
    }

    #[test]
    fn disabled_sequence_numbers_need_doc_values_only() {
        let flat = |v: Value| normalize_index_prefix(flatten_settings(v.as_object().unwrap()).unwrap());
        let s = validate_create_settings(&flat(json!({"disable_sequence_numbers": true}))).unwrap();
        assert_eq!(s.limit_settings, [(INDEX_DISABLE_SEQUENCE_NUMBERS.to_string(), "true".to_string())]);
        let e = validate_create_settings(&flat(json!({"disable_sequence_numbers": "yes"}))).unwrap_err();
        assert_eq!(e.reason, "Failed to parse value [yes] as only [true] or [false] are allowed.");
        let e = validate_create_settings(&flat(
            json!({"disable_sequence_numbers": true, "seq_no": {"index_options": "POINTS_AND_DOC_VALUES"}}),
        ))
        .unwrap_err();
        assert_eq!(e.error_type, "illegal_argument_exception");
        assert_eq!(
            e.reason,
            "The setting [index.disable_sequence_numbers] is only permitted when [index.seq_no.index_options] is set to [DOC_VALUES_ONLY]. Current value: [POINTS_AND_DOC_VALUES]."
        );
        validate_create_settings(&flat(json!({"disable_sequence_numbers": true, "seq_no": {"index_options": "DOC_VALUES_ONLY"}})))
            .unwrap();
        assert!(validate_create_settings(&flat(json!({"seq_no": {"index_options": "points"}}))).is_err());

        // the setting given, else true only for a strictly columnar index
        // created by the versions that disabled them for every such index
        let get = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| pairs.iter().find(|(key, _)| *key == k).map(|(_, v)| v.to_string())
        };
        assert!(sequence_numbers_disabled(&get(&[(INDEX_DISABLE_SEQUENCE_NUMBERS, "true")])).unwrap());
        assert!(!sequence_numbers_disabled(&get(&[])).unwrap());
        assert!(!sequence_numbers_disabled(&get(&[(INDEX_MODE, "columnar")])).unwrap());
        assert!(sequence_numbers_disabled(&get(&[(INDEX_MODE, "columnar"), ("index.version.created", "9080000")])).unwrap());
        assert!(sequence_numbers_disabled(&get(&[(INDEX_MODE, "columnar"), ("index.version.created", "9111005")])).unwrap());
        assert!(!sequence_numbers_disabled(&get(&[(INDEX_MODE, "logsdb"), ("index.version.created", "9080000")])).unwrap());
        // disabling them makes _seq_no doc values only by default
        assert!(seq_no_doc_values_only(&get(&[(INDEX_DISABLE_SEQUENCE_NUMBERS, "true")])).unwrap());
        assert!(!seq_no_doc_values_only(&get(&[])).unwrap());
    }
}
