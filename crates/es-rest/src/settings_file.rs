// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/node/InternalSettingsPreparer.java
//   server/src/main/java/org/elasticsearch/common/settings/Settings.java
//     (fromXContent, Builder.loadFromStream, processLegacyLists,
//     replacePropertyPlaceholders)
//   server/src/main/java/org/elasticsearch/common/settings/PropertyPlaceholder.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The node's settings as InternalSettingsPreparer.prepareEnvironment makes
// them: the config directory's elasticsearch.yml (environment variables
// `${NAME}` substituted line by line, then read as YAML and flattened into
// dotted keys), the command line's -E settings over it, `force.` keys moved
// to their names, and `${key}` placeholders replaced by other settings'
// values. Placeholders that resolve to nothing remove their setting.
//
// The YAML is read as Elasticsearch's YAML parser (Jackson's) types plain
// scalars: true/false/yes/no/on/off, in lower, capitalized or upper case,
// are booleans and become `true` or `false`; null, Null, NULL, `~` and an
// empty value are null, which a settings file may not hold; any other
// scalar keeps its text (a number's included).
//
// Not here: the `es.` system property overrides (loadOverrides; this node
// has no JVM system properties) and the defaults of cluster.name and
// node.name (ensureSpecialSettingsExist), which NodeSettings supplies.

use std::collections::BTreeMap;
use std::path::Path;

/// A setting's value: a string or a list of strings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Text(String),
    List(Vec<String>),
}

impl Value {
    /// Settings.toString: the value's Object.toString
    fn to_java_string(&self) -> String {
        match self {
            Value::Text(s) => s.clone(),
            Value::List(items) => format!("[{}]", items.join(", ")),
        }
    }
}

/// Settings.Builder's map: sorted by key
pub type SettingsMap = BTreeMap<String, Value>;

/// InternalSettingsPreparer.prepareEnvironment: the settings of the
/// config directory's elasticsearch.yml (when the node has a config
/// directory and the file exists), then the command line's.
pub fn prepare(
    config_dir: Option<&Path>,
    input: &[(String, String)],
    getenv: &dyn Fn(&str) -> Option<String>,
) -> Result<SettingsMap, String> {
    let mut output = SettingsMap::new();
    let file_name = "elasticsearch.yml";
    if let Some(dir) = config_dir {
        let config_file = dir.join(file_name);
        if config_file.exists() {
            load_config_with_substitutions(&mut output, &config_file, getenv)?;
        }
    }
    for (k, v) in input {
        output.insert(k.clone(), Value::Text(v.clone()));
    }
    process_legacy_lists(&mut output)?;
    replace_forced_settings(&mut output);
    replace_property_placeholders(&mut output)
        .map_err(|e| format!("SettingsException: Failed to replace property placeholders from [{file_name}]; caused by: {e}"))?;
    Ok(output)
}

/// InternalSettingsPreparer.loadConfigWithSubstitutions: each line's
/// `${NAME}` replaced by the environment variable NAME where it is set
/// (left as it is otherwise, for the placeholders read later); a `${`
/// without its `}` ends the line's substitutions.
fn load_config_with_substitutions(
    output: &mut SettingsMap,
    config_file: &Path,
    getenv: &dyn Fn(&str) -> Option<String>,
) -> Result<(), String> {
    let load_error = |cause: String| format!("SettingsException: Failed to load settings from {}; caused by: {cause}", config_file.display());
    let bytes = std::fs::read(config_file).map_err(|e| load_error(e.to_string()))?;
    let text = String::from_utf8(bytes).map_err(|_| load_error("MalformedInputException: Input length = 1".into()))?;
    let mut builder = String::with_capacity(text.len());
    for line in java_lines(&text) {
        let mut next = 0;
        while let Some(dollar) = line[next..].find("${").map(|i| i + next) {
            let Some(close) = line[dollar + 2..].find('}').map(|i| i + dollar + 2) else {
                // no close: the rest of the line is copied as it is
                break;
            };
            builder.push_str(&line[next..dollar]);
            next = close + 1;
            match getenv(&line[dollar + 2..close]) {
                Some(value) => builder.push_str(&value),
                // left for the setting based substitution after parsing
                None => builder.push_str(&line[dollar..next]),
            }
        }
        builder.push_str(&line[next..]);
        builder.push('\n');
    }
    let file_name = config_file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    load_from_stream(output, &file_name, &builder)
}

/// BufferedReader.readLine: lines ended by \n, \r or \r\n
fn java_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let bytes = text.as_bytes();
    let (mut start, mut i) = (0, 0);
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                lines.push(&text[start..i]);
                start = i + 1;
            }
            b'\r' => {
                lines.push(&text[start..i]);
                if bytes.get(i + 1) == Some(&b'\n') {
                    i += 1;
                }
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if start < bytes.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// A YAML node, with the position (1-based line and column) of a scalar
enum Yaml {
    Scalar { value: String, plain: bool, line: u64, column: u64 },
    Seq(Vec<Yaml>),
    Map(Vec<(String, Yaml)>),
}

impl Yaml {
    /// The token Jackson's YAML parser makes of it
    fn token(&self) -> &'static str {
        match self {
            Yaml::Seq(_) => "START_ARRAY",
            Yaml::Map(_) => "START_OBJECT",
            Yaml::Scalar { .. } => match self.scalar() {
                Scalar::Null => "VALUE_NULL",
                Scalar::Boolean(_) => "VALUE_BOOLEAN",
                Scalar::Text(_) => "VALUE_STRING",
            },
        }
    }

    fn scalar(&self) -> Scalar<'_> {
        let Yaml::Scalar { value, plain, .. } = self else { return Scalar::Null };
        if !plain {
            return Scalar::Text(value);
        }
        match value.as_str() {
            "" | "~" | "null" | "Null" | "NULL" => Scalar::Null,
            "true" | "True" | "TRUE" | "yes" | "Yes" | "YES" | "on" | "On" | "ON" => Scalar::Boolean(true),
            "false" | "False" | "FALSE" | "no" | "No" | "NO" | "off" | "Off" | "OFF" => Scalar::Boolean(false),
            _ => Scalar::Text(value),
        }
    }
}

enum Scalar<'a> {
    Null,
    Boolean(bool),
    Text(&'a str),
}

enum Frame {
    Seq(Vec<Yaml>),
    Map(Vec<(String, Yaml)>, Option<String>),
}

/// The YAML document of a settings file, if it holds one. Keys repeated in
/// a mapping fail, as the strict duplicate detection Elasticsearch's YAML
/// parser runs with does.
fn parse_yaml(text: &str) -> Result<Option<Yaml>, String> {
    use libyaml_safer::{EventData, ScalarStyle};
    let mut parser = libyaml_safer::Parser::new();
    parser.set_input(text.as_bytes());
    let mut stack: Vec<Frame> = Vec::new();
    let mut root: Option<Yaml> = None;
    let mut documents = 0;
    for event in parser {
        let event = event.map_err(|e| e.to_string())?;
        let done = match event.data {
            EventData::DocumentStart { .. } => {
                documents += 1;
                if documents > 1 {
                    return Err(format!(
                        "malformed, expected end of settings but encountered additional content starting at line number: [{}], column number: [{}]",
                        event.start_mark.line + 1,
                        event.start_mark.column + 1
                    ));
                }
                continue;
            }
            EventData::Scalar { value, style, .. } => Yaml::Scalar {
                value,
                plain: style == ScalarStyle::Plain,
                line: event.start_mark.line + 1,
                column: event.start_mark.column + 1,
            },
            EventData::SequenceStart { .. } => {
                stack.push(Frame::Seq(Vec::new()));
                continue;
            }
            EventData::MappingStart { .. } => {
                stack.push(Frame::Map(Vec::new(), None));
                continue;
            }
            EventData::SequenceEnd | EventData::MappingEnd => match stack.pop() {
                Some(Frame::Seq(items)) => Yaml::Seq(items),
                Some(Frame::Map(entries, _)) => Yaml::Map(entries),
                None => return Err("unbalanced YAML events".into()),
            },
            EventData::Alias { .. } => return Err("YAML aliases are not supported in a settings file".into()),
            _ => continue,
        };
        match stack.last_mut() {
            None => root = Some(done),
            Some(Frame::Seq(items)) => items.push(done),
            Some(Frame::Map(entries, key)) => match key.take() {
                None => match done {
                    Yaml::Scalar { value, .. } => {
                        if entries.iter().any(|(k, _)| *k == value) {
                            return Err(format!("Duplicate field '{value}'"));
                        }
                        *key = Some(value);
                    }
                    _ => return Err("a YAML key that is not a scalar".into()),
                },
                Some(k) => entries.push((k, done)),
            },
        }
    }
    Ok(root)
}

/// Settings.Builder.loadFromStream(resourceName, is, false): an empty
/// document adds nothing; a null value fails (an ElasticsearchParseException,
/// as it is); any other failure is a SettingsException naming the resource.
fn load_from_stream(output: &mut SettingsMap, resource_name: &str, text: &str) -> Result<(), String> {
    let wrap = |cause: String| format!("SettingsException: Failed to load settings from [{resource_name}]; caused by: {cause}");
    let Some(root) = parse_yaml(text).map_err(wrap)? else {
        return Ok(());
    };
    let Yaml::Map(entries) = &root else {
        return Err(wrap(format!(
            "ParsingException: Failed to parse object: expecting token of type [START_OBJECT] but found [{}]",
            root.token()
        )));
    };
    let mut settings = SettingsMap::new();
    from_xcontent(entries, &mut String::new(), &mut settings).map_err(|e| match e {
        Failure::Parse(message) => format!("ElasticsearchParseException: {message}"),
        Failure::Other(message) => wrap(message),
    })?;
    output.extend(settings);
    process_legacy_lists(output)
}

enum Failure {
    Parse(String),
    Other(String),
}

/// Settings.fromXContent: maps flattened into dotted keys, lists of
/// values kept as lists, booleans as `true` or `false`.
fn from_xcontent(entries: &[(String, Yaml)], key: &mut String, out: &mut SettingsMap) -> Result<(), Failure> {
    let length = key.len();
    for (name, value) in entries {
        key.truncate(length);
        key.push_str(name);
        match value {
            Yaml::Map(inner) => {
                key.push('.');
                from_xcontent(inner, key, out)?;
            }
            Yaml::Seq(items) => {
                let mut list = Vec::new();
                for item in items {
                    // a string, number or boolean item: its text as written
                    match item {
                        Yaml::Scalar { value, .. } if !matches!(item.scalar(), Scalar::Null) => list.push(value.clone()),
                        _ => return Err(Failure::Other("IllegalStateException: only value lists are allowed in serialized settings".into())),
                    }
                }
                // putList: the key's other value goes
                out.insert(key.clone(), Value::List(list));
            }
            Yaml::Scalar { line, column, .. } => match value.scalar() {
                Scalar::Null => {
                    return Err(Failure::Parse(format!(
                        "null-valued setting found for key [{key}] found at line number [{line}], column number [{column}]"
                    )))
                }
                Scalar::Boolean(b) => {
                    out.insert(key.clone(), Value::Text(b.to_string()));
                }
                Scalar::Text(s) => {
                    out.insert(key.clone(), Value::Text(s.to_string()));
                }
            },
        }
    }
    key.truncate(length);
    Ok(())
}

/// Settings.Builder.processLegacyLists: `key.0`, `key.1`, ... become the
/// list `key`, unless `key` has a value of its own.
fn process_legacy_lists(map: &mut SettingsMap) -> Result<(), String> {
    let keys: Vec<String> = map.keys().filter(|k| k.ends_with(".0")).cloned().collect();
    for key in keys {
        if !map.contains_key(&key) {
            continue;
        }
        let prefix = &key[..key.len() - 2];
        if let Some(existing) = map.get(prefix) {
            return Err(format!(
                "IllegalStateException: settings builder can't contain values for [{prefix}={}] and [{key}={}]",
                existing.to_java_string(),
                map[&key].to_java_string()
            ));
        }
        let mut values = Vec::new();
        for counter in 0.. {
            let list_key = format!("{prefix}.{counter}");
            match map.get(&list_key) {
                Some(Value::Text(v)) => {
                    values.push(v.clone());
                    map.remove(&list_key);
                }
                _ => break,
            }
        }
        map.insert(prefix.to_string(), Value::List(values));
    }
    Ok(())
}

/// InternalSettingsPreparer.replaceForcedSettings: `force.<key>` becomes
/// `<key>`
fn replace_forced_settings(map: &mut SettingsMap) {
    let forced: Vec<String> = map.keys().filter(|k| k.starts_with("force.")).cloned().collect();
    for key in forced {
        if let Some(value) = map.remove(&key) {
            map.insert(key["force.".len()..].to_string(), value);
        }
    }
}

/// Settings.Builder.replacePropertyPlaceholders: each value's `${key}`
/// placeholders, in key order, replaced by the settings' current values; a
/// value left empty removes its setting.
fn replace_property_placeholders(map: &mut SettingsMap) -> Result<(), String> {
    let keys: Vec<String> = map.keys().cloned().collect();
    for key in keys {
        let Some(value) = map.get(&key).cloned() else { continue };
        match value {
            Value::List(items) => {
                let mut resolved = Vec::with_capacity(items.len());
                for item in &items {
                    resolved.push(replace_placeholders(item, map)?);
                }
                if resolved != items {
                    map.insert(key, Value::List(resolved));
                }
            }
            Value::Text(text) => {
                let resolved = replace_placeholders(&text, map)?;
                if resolved.is_empty() {
                    map.remove(&key);
                } else {
                    map.insert(key, Value::Text(resolved));
                }
            }
        }
    }
    Ok(())
}

const PREFIX: &str = "${";
const SUFFIX: &str = "}";

/// PropertyPlaceholder.replacePlaceholders with the settings' resolver: a
/// missing `prompt.` placeholder leaves the value as it is, any other
/// missing one fails.
fn replace_placeholders(value: &str, map: &SettingsMap) -> Result<String, String> {
    parse_string_value(value, map, &mut Vec::new())
}

fn parse_string_value(value: &str, map: &SettingsMap, visited: &mut Vec<String>) -> Result<String, String> {
    let mut buf = value.to_string();
    let mut start = buf.find(PREFIX);
    while let Some(start_index) = start {
        let Some(end_index) = find_placeholder_end_index(&buf, start_index) else { break };
        let mut placeholder = buf[start_index + PREFIX.len()..end_index].to_string();
        if visited.contains(&placeholder) {
            return Err(format!("IllegalArgumentException: Circular placeholder reference '{placeholder}' in property definitions"));
        }
        visited.push(placeholder.clone());
        // the placeholders inside the placeholder's key
        placeholder = parse_string_value(&placeholder, map, visited)?;
        let mut default_value = None;
        if let Some(i) = placeholder.find(':') {
            default_value = Some(placeholder[i + 1..].to_string());
            placeholder.truncate(i);
        }
        let mut prop = map.get(&placeholder).map(Value::to_java_string).or(default_value);
        if prop.is_none() && placeholder.starts_with("prompt.") {
            // shouldIgnoreMissing, not shouldRemoveMissingPlaceholder
            return Ok(value.to_string());
        }
        let Some(found) = prop.take() else {
            return Err(format!("IllegalArgumentException: Could not resolve placeholder '{placeholder}'"));
        };
        // the placeholders inside the value found
        let resolved = parse_string_value(&found, map, visited)?;
        buf.replace_range(start_index..end_index + SUFFIX.len(), &resolved);
        let from = start_index + resolved.len();
        start = buf.get(from..).and_then(|rest| rest.find(PREFIX)).map(|i| i + from);
        // JVM quirk kept: the key without its default is what leaves the set
        if let Some(i) = visited.iter().position(|v| *v == placeholder) {
            visited.remove(i);
        }
    }
    Ok(buf)
}

/// PropertyPlaceholder.findPlaceholderEndIndex: the suffix that closes the
/// placeholder at `start`, nested placeholders counted.
fn find_placeholder_end_index(buf: &str, start: usize) -> Option<usize> {
    let bytes = buf.as_bytes();
    let mut index = start + PREFIX.len();
    let mut nested = 0;
    while index < bytes.len() {
        if bytes[index..].starts_with(SUFFIX.as_bytes()) {
            if nested > 0 {
                nested -= 1;
                index += SUFFIX.len();
            } else {
                return Some(index);
            }
        } else if bytes[index..].starts_with(PREFIX.as_bytes()) {
            nested += 1;
            index += PREFIX.len();
        } else {
            index += 1;
        }
    }
    None
}

/// The settings as the `key=value` pairs NodeSettings reads: a list joined
/// by commas, as a list setting's string form is split.
pub fn to_pairs(map: &SettingsMap) -> Vec<String> {
    map.iter()
        .map(|(k, v)| match v {
            Value::Text(s) => format!("{k}={s}"),
            Value::List(items) => format!("{k}={}", items.join(",")),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(text: &str) -> Result<SettingsMap, String> {
        let mut out = SettingsMap::new();
        load_from_stream(&mut out, "elasticsearch.yml", text)?;
        Ok(out)
    }

    fn text(s: &str) -> Value {
        Value::Text(s.into())
    }

    #[test]
    fn yaml_is_flattened_with_jacksons_scalar_types() {
        let map = load("cluster:\n  name: c1\nnode.attr:\n  a: yes\n  b: 'yes'\n  c: True\n  d: 0x10\n  e: y\npath.repo: [r1, r2]\n").unwrap();
        assert_eq!(map["cluster.name"], text("c1"));
        assert_eq!(map["node.attr.a"], text("true"));
        assert_eq!(map["node.attr.b"], text("yes"));
        assert_eq!(map["node.attr.c"], text("true"));
        assert_eq!(map["node.attr.d"], text("0x10"));
        assert_eq!(map["node.attr.e"], text("y"));
        assert_eq!(map["path.repo"], Value::List(vec!["r1".into(), "r2".into()]));
        assert!(load("").unwrap().is_empty());
        assert!(load("# only a comment\n").unwrap().is_empty());
    }

    #[test]
    fn nulls_duplicates_and_non_values_fail() {
        let e = load("a:\n  b: ~\n").unwrap_err();
        assert_eq!(e, "ElasticsearchParseException: null-valued setting found for key [a.b] found at line number [2], column number [6]");
        let e = load("a: 1\na: 2\n").unwrap_err();
        assert!(e.ends_with("caused by: Duplicate field 'a'"), "{e}");
        let e = load("a: [{b: 1}]\n").unwrap_err();
        assert!(e.ends_with("only value lists are allowed in serialized settings"), "{e}");
        let e = load("- a\n").unwrap_err();
        assert!(e.ends_with("expecting token of type [START_OBJECT] but found [START_ARRAY]"), "{e}");
    }

    #[test]
    fn legacy_lists_forced_settings_and_placeholders() {
        let env = |name: &str| (name == "ZZ_HOME").then(|| "/h".to_string());
        let mut map = load("l.0: a\nl.1: b\n").unwrap();
        assert_eq!(map["l"], Value::List(vec!["a".into(), "b".into()]));
        map.insert("force.x".into(), text("1"));
        replace_forced_settings(&mut map);
        assert_eq!(map["x"], text("1"));
        let input = [
            ("p".to_string(), "${q}/data".to_string()),
            ("q".to_string(), "${r:dflt}".to_string()),
            ("e".to_string(), "${missing:}".to_string()),
            ("s".to_string(), "${prompt.secret}".to_string()),
        ];
        let map = prepare(None, &input, &env).unwrap();
        assert_eq!(map["p"], text("dflt/data"));
        assert_eq!(map["q"], text("dflt"));
        assert!(!map.contains_key("e"));
        assert_eq!(map["s"], text("${prompt.secret}"));
        let e = prepare(None, &[("a".into(), "${nope}".into())], &env).unwrap_err();
        assert!(e.ends_with("Could not resolve placeholder 'nope'"), "{e}");
        let e = prepare(None, &[("a".into(), "${a}".into())], &env).unwrap_err();
        assert!(e.contains("Circular placeholder reference 'a'"), "{e}");
    }

    #[test]
    fn environment_variables_are_substituted_by_line() {
        let dir = std::env::temp_dir().join(format!("cz-settings-file-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("elasticsearch.yml"), "path.repo: ${ZZ_HOME}/repo\nnode.name: ${UNSET_ZZ}\nx: ${open\n").unwrap();
        let env = |name: &str| (name == "ZZ_HOME").then(|| "/h".to_string());
        let input = [("UNSET_ZZ".to_string(), "n1".to_string())];
        let map = prepare(Some(&dir), &input, &env).unwrap();
        assert_eq!(map["path.repo"], text("/h/repo"));
        assert_eq!(map["node.name"], text("n1"));
        assert_eq!(map["x"], text("${open"));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(java_lines("a\r\nb\rc\n\nd"), ["a", "b", "c", "", "d"]);
    }
}
