// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/common/util/FeatureFlag.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// A feature flag is on when the system property
// `es.<name>_feature_flag_enabled` says `true`; a release build (this node
// is one) leaves it off otherwise. Elasticsearch reads the JVM's system
// properties, which `-Dkey=value` options set (ES_JAVA_OPTS, jvm.options);
// this node has no JVM, so its launcher hands it the same `-D` options
// (set_system_properties) before anything reads a flag.
//
// JVM artifact: System.getProperty's process-wide table - replaced by a
// table set once at startup.

use std::collections::BTreeMap;
use std::sync::OnceLock;

static SYSTEM_PROPERTIES: OnceLock<BTreeMap<String, String>> = OnceLock::new();

/// The system properties of this process, as `-Dkey=value` options gave
/// them (a later option replaces an earlier one, as on a JVM command
/// line). Only the first call takes effect.
pub fn set_system_properties(properties: BTreeMap<String, String>) {
    let _ = SYSTEM_PROPERTIES.set(properties);
}

/// The `-D` options among `args`: `-Dkey=value`, or `-Dkey` for an empty
/// value, as a JVM reads them.
pub fn system_properties_of<'a>(args: impl IntoIterator<Item = &'a str>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for a in args {
        let Some(property) = a.strip_prefix("-D") else { continue };
        let (key, value) = property.split_once('=').unwrap_or((property, ""));
        if !key.is_empty() {
            out.insert(key.to_string(), value.to_string());
        }
    }
    out
}

/// System.getProperty
pub fn system_property(key: &str) -> Option<&'static str> {
    SYSTEM_PROPERTIES.get().and_then(|p| p.get(key)).map(String::as_str)
}

/// SliceIndexing.SLICE_FEATURE_FLAG's name
pub const SLICE_INDEXING: &str = "slice_indexing";

/// The flags this node reads, each checked when the node starts as the
/// FeatureFlag constants are when their classes load.
pub const FLAGS: &[&str] = &[SLICE_INDEXING];

/// The system property of the flag `name` (suffix "enabled").
pub fn property_name(name: &str) -> String {
    format!("es.{name}_feature_flag_enabled")
}

/// FeatureFlag(name) in a release build: Booleans.parseBoolean(property,
/// false); Err for a value other than `true` or `false`.
pub fn parse_flag(name: &str, value: Option<&str>) -> Result<bool, String> {
    match value {
        None => Ok(false),
        Some("true") => Ok(true),
        Some("false") => Ok(false),
        Some(v) => Err(format!("Invalid value [{v}] for system property [{}]", property_name(name))),
    }
}

/// FeatureFlag.isEnabled (a value that does not parse reads as off; the
/// node refuses to start with one, see check_flags).
pub fn is_enabled(name: &str) -> bool {
    parse_flag(name, system_property(&property_name(name))).unwrap_or(false)
}

/// The FeatureFlag constructors' validation of every flag this node reads.
pub fn check_flags() -> Result<(), String> {
    for name in FLAGS {
        parse_flag(name, system_property(&property_name(name)))?;
    }
    Ok(())
}

/// SliceIndexing.SLICE_FEATURE_FLAG.isEnabled()
pub fn slice_indexing() -> bool {
    is_enabled(SLICE_INDEXING)
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn flags_read_their_system_property() {
        let props = system_properties_of(["-Xms2g", "-Des.slice_indexing_feature_flag_enabled=true", "-Dempty", "-Da=1", "-Da=2"]);
        assert_eq!(props.get("es.slice_indexing_feature_flag_enabled").map(String::as_str), Some("true"));
        assert_eq!(props.get("empty").map(String::as_str), Some(""));
        assert_eq!(props.get("a").map(String::as_str), Some("2"));
        assert!(!props.contains_key("-Xms2g"));
        assert_eq!(parse_flag(SLICE_INDEXING, None), Ok(false));
        assert_eq!(parse_flag(SLICE_INDEXING, Some("true")), Ok(true));
        assert_eq!(
            parse_flag(SLICE_INDEXING, Some("yes")),
            Err("Invalid value [yes] for system property [es.slice_indexing_feature_flag_enabled]".to_string())
        );
    }
}
