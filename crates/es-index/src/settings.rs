// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   libs/core/src/main/java/org/elasticsearch/core/TimeValue.java (parseTimeValue)
//   server/src/main/java/org/elasticsearch/common/settings/Setting.java
//     (get: "Failed to parse value", parseInt bounds, timeSetting)
//   server/src/main/java/org/elasticsearch/common/settings/Settings.java
//     (Builder.loadFromMap flattening, normalizePrefix)
//   server/src/main/java/org/elasticsearch/cluster/metadata/IndexMetadata.java
//     (number_of_shards 1..1024, number_of_replicas >= 0, number_of_routing_shards
//     and getRoutingFactor)
//   server/src/main/java/org/elasticsearch/common/settings/AbstractScopedSettings.java
//     (validate: every key, the first failure with the others suppressed)
//   server/src/main/java/org/elasticsearch/index/IndexSettings.java (refresh_interval)
//   server/src/main/java/org/elasticsearch/action/support/ActiveShardCount.java (parseString)
//
// Setting values the way Elasticsearch reads them: request settings are
// flattened to dotted keys with string (or list) values, numbers keep their
// text, and typed reads fail with Elasticsearch's messages. Index creation
// accepts number_of_shards, number_of_replicas, number_of_routing_shards and
// refresh_interval; every other index setting is an explicit
// feature_not_supported error (the x-pack setting registry cannot be read, so
// an "unknown setting" verdict could be wrong).

use std::collections::BTreeMap;

use serde_json::Value;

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
    let normalized = value.to_lowercase();
    let normalized = normalized.trim_matches(|c: char| c <= ' ');
    let unit = |suffix: &str, nanos_per_unit: i128| -> Result<TimeMillis, EsException> {
        let n = parse_time_number(value, normalized, suffix, setting)?;
        Ok((n as i128 * nanos_per_unit / 1_000_000).clamp(i64::MIN as i128, i64::MAX as i128) as i64)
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
        Ok(-1)
    } else if !normalized.is_empty() && normalized.bytes().all(|b| b == b'0') {
        Ok(0)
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
}

pub const INDEX_NUMBER_OF_SHARDS: &str = "index.number_of_shards";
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
/// The index settings this node takes at index creation (others fail as
/// feature_not_supported, D-0004).
pub const SUPPORTED_INDEX_SETTINGS: [&str; 9] = [
    INDEX_NUMBER_OF_SHARDS,
    INDEX_NUMBER_OF_REPLICAS,
    INDEX_REFRESH_INTERVAL,
    INDEX_NUMBER_OF_ROUTING_SHARDS,
    BLOCK_SETTINGS[0],
    BLOCK_SETTINGS[1],
    BLOCK_SETTINGS[2],
    BLOCK_SETTINGS[3],
    BLOCK_SETTINGS[4],
];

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
/// IndexSettings.DEFAULT_REFRESH_INTERVAL
pub const DEFAULT_REFRESH_INTERVAL_MS: u64 = 1000;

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
    };
    for (key, raw) in settings {
        let block = BLOCK_SETTINGS.contains(&key.as_str());
        match key.as_str() {
            INDEX_NUMBER_OF_SHARDS | INDEX_NUMBER_OF_ROUTING_SHARDS => {}
            INDEX_NUMBER_OF_REPLICAS | INDEX_REFRESH_INTERVAL if *raw == SettingRaw::Null => {
                return Err(EsException::not_supported(format!("a null value for setting [{key}] is not supported yet")))
            }
            _ if block && *raw == SettingRaw::Null => {
                return Err(EsException::not_supported(format!("a null value for setting [{key}] is not supported yet")))
            }
            INDEX_NUMBER_OF_REPLICAS | INDEX_REFRESH_INTERVAL => {}
            _ if block => {}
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
                    // an int setting falling back to number_of_shards (its
                    // text, parsed under this key), at least 1; its validator
                    // reads number_of_shards again
                    let text = match raw {
                        SettingRaw::Null => shards_text.clone().unwrap_or_else(|| "1".into()),
                        _ => raw.as_text().expect("not null"),
                    };
                    let routing = parse_int_setting(&text, 1, i32::MAX as i64, key)? as i32;
                    let shards = read_shards()? as i32;
                    if routing < shards {
                        return Err(EsException::illegal_argument(format!(
                            "index.number_of_routing_shards [{routing}] must be >= index.number_of_shards [{shards}]"
                        )));
                    }
                    routing_factor(shards, routing)?;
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
}
