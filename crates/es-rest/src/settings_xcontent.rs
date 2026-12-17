// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/common/settings/Settings.java
//     (toXContent, toXContentFlat, filter)
//   server/src/main/java/org/elasticsearch/common/settings/SettingsFilter.java (filterSettings)
//   server/src/main/java/org/elasticsearch/cluster/metadata/IndexMetadata.java (addHumanReadableSettings)
//
// Index settings as responses print them. Settings keep a sorted map of
// flat keys; `flat_settings=true` prints that map as is. The default
// layout nests keys at each '.' (es_codec::settings_tree, which models the
// HashMap order of each level).

use std::collections::BTreeMap;

use es_codec::index_metadata::SettingValue;
use es_codec::settings_tree::{structured, SettingsNode};

use crate::glob::{glob_match, is_simple_match_pattern, simple_match_any};
use crate::json::string;

/// A Settings instance: flat keys in sorted (TreeMap) order.
pub type Settings = BTreeMap<String, SettingValue>;

/// Settings.filter(key -> Regex.simpleMatch(patterns, key))
pub fn retain_matching(settings: &Settings, patterns: &[String]) -> Settings {
    settings.iter().filter(|(k, _)| simple_match_any(patterns, k)).map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// SettingsFilter.filterSettings(patterns, settings): exact names are
/// removed, then every key matching one of the wildcard patterns.
pub fn remove_filtered(settings: &Settings, patterns: &[String]) -> Settings {
    let mut out = settings.clone();
    let mut wildcards = Vec::new();
    for p in patterns {
        if is_simple_match_pattern(p) {
            wildcards.push(p.clone());
        } else {
            out.remove(p);
        }
    }
    if !wildcards.is_empty() {
        out.retain(|k, _| !wildcards.iter().any(|w| glob_match(w, k)));
    }
    out
}

/// IndexMetadata.addHumanReadableSettings: index.version.created_string
/// (the release the creating version belongs to) and
/// index.creation_date_string (ISO-8601, UTC).
pub fn add_human_readable(settings: &Settings) -> Settings {
    let mut out = settings.clone();
    let get = |k: &str| match settings.get(k) {
        Some(SettingValue::Str(s)) => Some(s.as_str()),
        _ => None,
    };
    if let Some(id) = get("index.version.created").and_then(|v| v.parse::<i32>().ok()) {
        if id != 0 {
            out.insert("index.version.created_string".into(), SettingValue::Str(crate::index_versions::to_release_version(id)));
        }
    }
    if let Some(millis) = get("index.creation_date").and_then(|v| v.parse::<i64>().ok()) {
        out.insert("index.creation_date_string".into(), SettingValue::Str(zoned_date_time_utc(millis)));
    }
    out
}

/// ZonedDateTime.ofInstant(Instant.ofEpochMilli(millis), ZoneOffset.UTC)
/// .toString(): LocalDateTime.toString (seconds and the fraction only when
/// non-zero; the fraction in groups of three digits) followed by "Z".
pub fn zoned_date_time_utc(millis: i64) -> String {
    let days = millis.div_euclid(86_400_000);
    let ms_of_day = millis.rem_euclid(86_400_000);
    let (year, month, day) = civil_from_days(days);
    let (hour, minute, second, milli) =
        (ms_of_day / 3_600_000, (ms_of_day / 60_000) % 60, (ms_of_day / 1000) % 60, ms_of_day % 1000);
    // LocalDate.toString
    let date = if year.abs() < 1000 {
        if year < 0 {
            format!("-{:04}-{month:02}-{day:02}", -year)
        } else {
            format!("{year:04}-{month:02}-{day:02}")
        }
    } else if year > 9999 {
        format!("+{year}-{month:02}-{day:02}")
    } else {
        format!("{year}-{month:02}-{day:02}")
    };
    // LocalTime.toString
    let mut time = format!("{hour:02}:{minute:02}");
    if second > 0 || milli > 0 {
        time.push_str(&format!(":{second:02}"));
        if milli > 0 {
            time.push_str(&format!(".{milli:03}"));
        }
    }
    format!("{date}T{time}Z")
}

/// Proleptic Gregorian date of a day count since 1970-01-01.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Settings.toXContent: the members of the settings object (without the
/// braces), flat or nested.
pub fn to_xcontent(settings: &Settings, flat: bool) -> String {
    to_xcontent_nullable(settings.iter().map(|(k, v)| (k, Some(v))), flat)
}

/// Settings.toXContent over settings that may hold null values (template
/// settings keep them).
pub fn to_xcontent_nullable<'a>(settings: impl IntoIterator<Item = (&'a String, Option<&'a SettingValue>)>, flat: bool) -> String {
    let mut members = Vec::new();
    if flat {
        for (k, v) in settings {
            members.push(format!("{}:{}", string(k), render_value(v)));
        }
    } else {
        for (k, n) in structured(settings) {
            members.push(format!("{}:{}", string(&k), render(&n)));
        }
    }
    members.join(",")
}

fn render_value(v: Option<&SettingValue>) -> String {
    match v {
        None => "null".into(),
        Some(SettingValue::Str(s)) => string(s),
        Some(SettingValue::List(l)) => format!("[{}]", l.iter().map(|s| string(s)).collect::<Vec<_>>().join(",")),
    }
}

fn render(n: &SettingsNode) -> String {
    match n {
        SettingsNode::Value(v) => render_value(v.as_ref()),
        SettingsNode::Map(m) => {
            let members: Vec<String> = m.iter().map(|(k, v)| format!("{}:{}", string(k), render(v))).collect();
            format!("{{{}}}", members.join(","))
        }
        SettingsNode::Array(items) => format!("[{}]", items.iter().map(render).collect::<Vec<_>>().join(",")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(pairs: &[(&str, &str)]) -> Settings {
        pairs.iter().map(|(k, v)| (k.to_string(), SettingValue::Str(v.to_string()))).collect()
    }

    #[test]
    fn nested_layout_follows_hash_map_order() {
        // spike6 as Elasticsearch 9.6.0 printed GET /spike6/_settings
        let s = settings(&[
            ("index.creation_date", "1797433716797"),
            ("index.number_of_replicas", "0"),
            ("index.number_of_shards", "1"),
            ("index.provided_name", "spike6"),
            ("index.refresh_interval", "-1"),
            ("index.routing.allocation.include._tier_preference", "data_content"),
            ("index.uuid", "rkAnIJP0RIGVA0LazT5tXQ"),
            ("index.version.created", "9127000"),
        ]);
        assert_eq!(
            format!("{{{}}}", to_xcontent(&s, false)),
            r#"{"index":{"routing":{"allocation":{"include":{"_tier_preference":"data_content"}}},"refresh_interval":"-1","number_of_shards":"1","provided_name":"spike6","creation_date":"1797433716797","number_of_replicas":"0","uuid":"rkAnIJP0RIGVA0LazT5tXQ","version":{"created":"9127000"}}}"#
        );
        let human = add_human_readable(&s);
        assert_eq!(
            format!("{{{}}}", to_xcontent(&human, false)),
            r#"{"index":{"creation_date_string":"2026-12-16T15:08:36.797Z","routing":{"allocation":{"include":{"_tier_preference":"data_content"}}},"refresh_interval":"-1","number_of_shards":"1","provided_name":"spike6","creation_date":"1797433716797","number_of_replicas":"0","uuid":"rkAnIJP0RIGVA0LazT5tXQ","version":{"created_string":"9.6.0","created":"9127000"}}}"#
        );
        assert_eq!(
            format!("{{{}}}", to_xcontent(&retain_matching(&s, &["index.number*".into()]), false)),
            r#"{"index":{"number_of_shards":"1","number_of_replicas":"0"}}"#
        );
    }

    #[test]
    fn values_and_maps_sharing_a_key_fall_back_to_dots() {
        // String.hashCode buckets in a 4-slot table: "a" -> 1, "a.b" -> 0,
        // "x" -> 0 (inserted after "a.b")
        let s = settings(&[("a", "1"), ("a.b", "2"), ("x.0", "p"), ("x.1", "q")]);
        assert_eq!(format!("{{{}}}", to_xcontent(&s, false)), r#"{"a.b":"2","x":["p","q"],"a":"1"}"#);
        assert_eq!(format!("{{{}}}", to_xcontent(&s, true)), r#"{"a":"1","a.b":"2","x.0":"p","x.1":"q"}"#);
    }

    #[test]
    fn zoned_date_time_to_string() {
        assert_eq!(zoned_date_time_utc(1_797_433_716_797), "2026-12-16T15:08:36.797Z");
        assert_eq!(zoned_date_time_utc(0), "1970-01-01T00:00Z");
        assert_eq!(zoned_date_time_utc(1_000), "1970-01-01T00:00:01Z");
        assert_eq!(zoned_date_time_utc(-1), "1969-12-31T23:59:59.999Z");
    }

    #[test]
    fn settings_filter_removes_names_then_patterns() {
        let s = settings(&[("index.uuid", "u"), ("index.number_of_shards", "1"), ("index.provided_name", "p")]);
        let out = remove_filtered(&s, &["index.uuid".into(), "*.provided*".into()]);
        assert_eq!(out.keys().collect::<Vec<_>>(), ["index.number_of_shards"]);
    }
}
