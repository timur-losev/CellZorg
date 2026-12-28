// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/user-agent/src/main/java/org/elasticsearch/useragent/UserAgentParserImpl.java
//   modules/user-agent/src/main/java/org/elasticsearch/useragent/DeviceTypeParser.java
//   modules/user-agent/src/main/java/org/elasticsearch/useragent/UserAgentParserRegistryImpl.java
//   modules/user-agent/src/main/java/org/elasticsearch/useragent/UserAgentPlugin.java
//   modules/ingest-common/src/main/java/org/elasticsearch/ingest/common/UserAgentProcessor.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The user_agent processor: a user agent string matched against the
// uap-core regular expressions (resources/user-agent, Apache-2.0, see
// THIRD_PARTY_LICENSES.md) for its browser, operating system, device and
// device type.
//
// JVM artifact: UserAgentCache memoizes the details of an agent string
// (the parse is a pure function of it); each document is parsed afresh
// here, with the same details.
//
// The registry: the default parser, and one per `*.yml` file directly in
// the config directory's `user-agent` and `ingest-user-agent` directories
// (named by its file name, the latter's winning), read once when the node
// starts; a file that does not parse stops the start.

use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

use cr_java_regex::{Pattern, CASE_INSENSITIVE};
use es_data::json::JVal;
use es_index::errors::EsException;

use crate::ingest::{configuration_exception, read_boolean, read_optional_string, read_string, ConfigMap};
use crate::ingest_doc::{node, string_node, IngestDoc};
use crate::ingest_mutate::regex_match_error;
use crate::ingest_parse::{read_optional_list, string_list};
use crate::ingest_pipeline::Kind;

const TYPE: &str = "user_agent";
/// UserAgentParserRegistry.DEFAULT_PARSER_NAME
const DEFAULT_PARSER_NAME: &str = "_default_";

const REGEXES: &str = include_str!("../resources/user-agent/regexes.yml");
const DEVICE_TYPE_REGEXES: &str = include_str!("../resources/user-agent/device_type_regexes.yml");

// ------------------------------------------------------------ YAML

/// A YAML node of the regex files: their values are read as text.
enum Yaml {
    Scalar(String),
    Seq(Vec<Yaml>),
    Map(Vec<(String, Yaml)>),
}

enum Frame {
    Seq(Vec<Yaml>),
    Map(Vec<(String, Yaml)>, Option<String>),
}

/// The first document of a YAML text.
fn parse_yaml(text: &str) -> Result<Yaml, String> {
    use libyaml_safer::EventData;
    let mut parser = libyaml_safer::Parser::new();
    parser.set_input(text.as_bytes());
    let mut stack: Vec<Frame> = Vec::new();
    let mut root: Option<Yaml> = None;
    for event in parser {
        let event = event.map_err(|e| e.to_string())?;
        let done = match event.data {
            EventData::Scalar { value, .. } => Yaml::Scalar(value),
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
            EventData::Alias { .. } => return Err("YAML aliases are not read in a regex file".into()),
            _ => continue,
        };
        match stack.last_mut() {
            None => {
                if root.is_none() {
                    root = Some(done);
                }
            }
            Some(Frame::Seq(items)) => items.push(done),
            Some(Frame::Map(entries, key)) => match key.take() {
                None => match done {
                    Yaml::Scalar(k) => *key = Some(k),
                    _ => return Err("a YAML key that is not a scalar".into()),
                },
                Some(k) => entries.push((k, done)),
            },
        }
    }
    root.ok_or_else(|| "an empty YAML document".into())
}

/// UserAgentParserImpl.readParserConfigurations: each entry's fields as
/// text (a repeated field: its last value).
fn parser_configurations(list: &Yaml) -> Result<Vec<Vec<(String, String)>>, String> {
    let Yaml::Seq(items) = list else {
        return Err("malformed regular expression file, should continue with 'array' after 'object'".into());
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Yaml::Map(entries) = item else {
            return Err("malformed regular expression file, expecting 'object'".into());
        };
        let mut map: Vec<(String, String)> = Vec::with_capacity(entries.len());
        for (k, v) in entries {
            let Yaml::Scalar(text) = v else {
                return Err(format!("malformed regular expression file, the value of [{k}] is not text"));
            };
            match map.iter_mut().find(|(key, _)| key == k) {
                Some((_, slot)) => *slot = text.clone(),
                None => map.push((k.clone(), text.clone())),
            }
        }
        out.push(map);
    }
    Ok(out)
}

fn get<'a>(map: &'a [(String, String)], key: &str) -> Option<&'a str> {
    map.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

fn get_owned(map: &[(String, String)], key: &str) -> Option<String> {
    get(map, key).map(str::to_string)
}

// ------------------------------------------------------------ parser

/// VersionedName
#[derive(Clone, Debug, PartialEq)]
struct VersionedName {
    name: String,
    version: Option<String>,
}

/// Details: what a user agent string tells
#[derive(Clone, Debug, PartialEq)]
struct Details {
    name: Option<String>,
    version: Option<String>,
    os: Option<VersionedName>,
    os_full: Option<String>,
    device: Option<VersionedName>,
    device_type: Option<String>,
}

/// UserAgentSubpattern: one of user agent, operating system, device
struct SubPattern {
    pattern: Pattern,
    name_replacement: Option<String>,
    v1_replacement: Option<String>,
    v2_replacement: Option<String>,
    v3_replacement: Option<String>,
    v4_replacement: Option<String>,
}

/// The groups of a pattern's first match in a text, or None.
fn find(pattern: &Pattern, text: &str) -> Result<Option<Vec<Option<String>>>, EsException> {
    let mut matcher = pattern.matcher(text.encode_utf16().collect(), None);
    if !matcher.find().map_err(regex_match_error)? {
        return Ok(None);
    }
    let count = matcher.group_count();
    let mut groups = Vec::with_capacity(count + 1);
    for i in 0..=count {
        let group = matcher.group(i as i64).map_err(regex_match_error)?;
        groups.push(group.map(|g| String::from_utf16_lossy(&g)));
    }
    Ok(Some(groups))
}

/// nameReplacement with its first `$1` replaced by group 1, when the
/// pattern has that group and it matched
fn replace_name(replacement: &str, groups: &[Option<String>]) -> String {
    match groups.get(1) {
        Some(Some(group)) if replacement.contains("$1") => replacement.replacen("$1", group, 1),
        _ => replacement.to_string(),
    }
}

impl SubPattern {
    fn match_agent(&self, agent: &str) -> Result<Option<VersionedName>, EsException> {
        let Some(groups) = find(&self.pattern, agent)? else {
            return Ok(None);
        };
        let group_count = groups.len() - 1;
        let group = |i: usize| if group_count >= i { groups[i].clone() } else { None };
        let name = match &self.name_replacement {
            Some(r) => Some(replace_name(r, &groups)),
            None => group(1),
        };
        let pick = |replacement: &Option<String>, i: usize| replacement.clone().or_else(|| group(i));
        let major = pick(&self.v1_replacement, 2);
        let minor = pick(&self.v2_replacement, 3);
        let patch = pick(&self.v3_replacement, 4);
        let build = pick(&self.v4_replacement, 5);
        Ok(name.map(|name| VersionedName { name, version: version_to_string(major, minor, patch, build) }))
    }
}

fn has_length(s: &Option<String>) -> bool {
    s.as_deref().is_some_and(|s| !s.is_empty())
}

/// UserAgentParserImpl.versionToString: the dot-separated version, None
/// without a major
fn version_to_string(major: Option<String>, minor: Option<String>, patch: Option<String>, build: Option<String>) -> Option<String> {
    if !has_length(&major) {
        return None;
    }
    let mut version = major.unwrap_or_default();
    if has_length(&minor) {
        version.push('.');
        version.push_str(minor.as_deref().unwrap_or_default());
        if has_length(&patch) {
            version.push('.');
            version.push_str(patch.as_deref().unwrap_or_default());
            if has_length(&build) {
                version.push('.');
                version.push_str(build.as_deref().unwrap_or_default());
            }
        }
    }
    Some(version)
}

fn find_match(patterns: &[SubPattern], agent: &str) -> Result<Option<VersionedName>, EsException> {
    for pattern in patterns {
        if let Some(found) = pattern.match_agent(agent)? {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

/// UserAgentParserImpl.compilePattern: the flag `i` is the one honoured
fn compile_pattern(regex: Option<&str>, flag: Option<&str>) -> Result<Pattern, String> {
    let regex = regex.ok_or("a parser entry without a regex")?;
    let flags = if flag == Some("i") { CASE_INSENSITIVE } else { 0 };
    Pattern::compile(regex, flags).map_err(|e| format!("{e:?}"))
}

struct UserAgentParser {
    ua_patterns: Vec<SubPattern>,
    os_patterns: Vec<SubPattern>,
    device_patterns: Vec<SubPattern>,
    device_types: DeviceTypeParser,
}

impl std::fmt::Debug for UserAgentParser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UserAgentParser")
            .field("ua_patterns", &self.ua_patterns.len())
            .field("os_patterns", &self.os_patterns.len())
            .field("device_patterns", &self.device_patterns.len())
            .finish_non_exhaustive()
    }
}

impl UserAgentParser {
    /// UserAgentParserImpl(name, regexStream, deviceTypeRegexStream, cache)
    fn new(regexes: &str, device_type_regexes: &str) -> Result<UserAgentParser, String> {
        let root = parse_yaml(regexes)?;
        let mut parser = UserAgentParser {
            ua_patterns: Vec::new(),
            os_patterns: Vec::new(),
            device_patterns: Vec::new(),
            device_types: DeviceTypeParser::new(device_type_regexes)?,
        };
        if let Yaml::Map(sections) = &root {
            for (name, list) in sections {
                let keys: [&str; 5] = match name.as_str() {
                    "user_agent_parsers" => ["family_replacement", "v1_replacement", "v2_replacement", "v3_replacement", "v4_replacement"],
                    "os_parsers" => ["os_replacement", "os_v1_replacement", "os_v2_replacement", "os_v3_replacement", "os_v4_replacement"],
                    "device_parsers" => ["device_replacement", "", "", "", ""],
                    _ => continue,
                };
                let mut patterns = Vec::new();
                for map in parser_configurations(list)? {
                    let replacement = |k: &str| if k.is_empty() { None } else { get_owned(&map, k) };
                    patterns.push(SubPattern {
                        pattern: compile_pattern(get(&map, "regex"), get(&map, "regex_flag"))?,
                        name_replacement: replacement(keys[0]),
                        v1_replacement: replacement(keys[1]),
                        v2_replacement: replacement(keys[2]),
                        v3_replacement: replacement(keys[3]),
                        v4_replacement: replacement(keys[4]),
                    });
                }
                match name.as_str() {
                    "user_agent_parsers" => parser.ua_patterns.extend(patterns),
                    "os_parsers" => parser.os_patterns.extend(patterns),
                    _ => parser.device_patterns.extend(patterns),
                }
            }
        }
        if parser.ua_patterns.is_empty() && parser.os_patterns.is_empty() && parser.device_patterns.is_empty() {
            return Err("not a valid regular expression file".into());
        }
        Ok(parser)
    }

    /// parseUserAgentInfo
    fn parse(&self, agent: &str, extract_device_type: bool) -> Result<Details, EsException> {
        let user_agent = find_match(&self.ua_patterns, agent)?;
        let operating_system = find_match(&self.os_patterns, agent)?;
        let device = find_match(&self.device_patterns, agent)?;
        let device_type = if extract_device_type {
            Some(self.device_types.find_device_type(agent, user_agent.as_ref(), operating_system.as_ref(), device.as_ref())?)
        } else {
            None
        };
        let os_full = operating_system.as_ref().and_then(|os| os.version.as_ref().map(|v| format!("{} {}", os.name, v)));
        Ok(Details {
            name: user_agent.as_ref().map(|u| u.name.clone()),
            version: user_agent.and_then(|u| u.version),
            os: operating_system,
            os_full,
            device,
            device_type,
        })
    }
}

// ------------------------------------------------------------ device types

const OS_PARSERS: &str = "os_parsers";
const BROWSER_PARSER: &str = "browser_parsers";
const DEVICE_PARSER: &str = "device_parsers";
const AGENT_STRING_PARSER: &str = "agent_string_parsers";
const PATTERN_LIST_KEYS: [&str; 4] = [OS_PARSERS, BROWSER_PARSER, DEVICE_PARSER, AGENT_STRING_PARSER];

/// DeviceTypeParser.DeviceTypeSubPattern
struct DeviceTypeSubPattern {
    pattern: Pattern,
    name_replacement: Option<String>,
}

impl DeviceTypeSubPattern {
    fn match_string(&self, text: &str) -> Result<Option<String>, EsException> {
        let Some(groups) = find(&self.pattern, text)? else {
            return Ok(None);
        };
        Ok(self.name_replacement.as_deref().map(|r| replace_name(r, &groups)))
    }
}

/// DeviceTypeParser: the patterns of each of PATTERN_LIST_KEYS
struct DeviceTypeParser {
    patterns: Vec<(String, Vec<DeviceTypeSubPattern>)>,
}

impl DeviceTypeParser {
    fn new(text: &str) -> Result<DeviceTypeParser, String> {
        let root = parse_yaml(text)?;
        let mut patterns: Vec<(String, Vec<DeviceTypeSubPattern>)> = Vec::new();
        if let Yaml::Map(sections) = &root {
            for (name, list) in sections {
                if !PATTERN_LIST_KEYS.contains(&name.as_str()) {
                    continue;
                }
                let mut subs = Vec::new();
                for map in parser_configurations(list)? {
                    subs.push(DeviceTypeSubPattern {
                        pattern: compile_pattern(get(&map, "regex"), None)?,
                        name_replacement: get_owned(&map, "replacement"),
                    });
                }
                match patterns.iter_mut().find(|(k, _)| k == name) {
                    Some((_, slot)) => *slot = subs,
                    None => patterns.push((name.clone(), subs)),
                }
            }
        }
        if patterns.len() != PATTERN_LIST_KEYS.len() {
            return Err("not a valid regular expression file".into());
        }
        Ok(DeviceTypeParser { patterns })
    }

    fn list(&self, key: &str) -> &[DeviceTypeSubPattern] {
        self.patterns.iter().find(|(k, _)| k == key).map(|(_, p)| p.as_slice()).unwrap_or_default()
    }

    fn find_match(&self, key: &str, text: &str) -> Result<Option<String>, EsException> {
        for pattern in self.list(key) {
            if let Some(name) = pattern.match_string(text)? {
                return Ok(Some(name));
            }
        }
        Ok(None)
    }

    /// findDeviceType(agentString, userAgent, os, device): the agent
    /// string's own type first, else the strongest of the types its parts
    /// tell
    fn find_device_type(
        &self,
        agent: &str,
        user_agent: Option<&VersionedName>,
        os: Option<&VersionedName>,
        device: Option<&VersionedName>,
    ) -> Result<String, EsException> {
        if let Some(found) = self.find_match(AGENT_STRING_PARSER, agent)? {
            return Ok(found);
        }
        let mut extracted: Vec<String> = Vec::new();
        for (key, part) in [(OS_PARSERS, os), (BROWSER_PARSER, user_agent), (DEVICE_PARSER, device)] {
            if let Some(part) = part {
                if let Some(found) = self.find_match(key, &part.name)? {
                    extracted.push(found);
                }
            }
        }
        for kind in ["Robot", "Tablet", "Phone", "Desktop"] {
            if extracted.iter().any(|t| t == kind) {
                return Ok(kind.to_string());
            }
        }
        Ok("Other".to_string())
    }
}

/// The parsers of the config directory's regex files, by file name
static CUSTOM_PARSERS: OnceLock<HashMap<String, UserAgentParser>> = OnceLock::new();

/// UserAgentPlugin.createRegistry: the parsers of the regex files in the
/// config directory's `user-agent` and `ingest-user-agent` directories,
/// read when the node starts (a node without a config directory has none).
pub fn install_registry() -> Result<(), String> {
    let mut parsers = HashMap::new();
    if let Some(env) = es_data::environment::installed() {
        for dir in ["user-agent", "ingest-user-agent"] {
            read_regex_files(&env.config_dir().join(dir), &mut parsers)?;
        }
    }
    let _ = CUSTOM_PARSERS.set(parsers);
    Ok(())
}

/// UserAgentParserRegistryImpl.readAndAppendUserAgentParsers: the regular
/// files (links are not followed) directly in `dir` whose name matches the
/// glob `**.yml` (case-insensitively on Windows, as its file system's path
/// matcher does). A directory that cannot be listed or a file that cannot
/// be read ends the directory's files, as the IOException Elasticsearch
/// logs does; a file that does not parse fails.
fn read_regex_files(dir: &Path, parsers: &mut HashMap<String, UserAgentParser>) -> Result<(), String> {
    if !dir.is_dir() {
        return Ok(());
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        eprintln!("Error reading custom user agent regex files, falling back to builtin regex files");
        return Ok(());
    };
    for entry in entries {
        let Ok(entry) = entry else { break };
        let Some(name) = entry.file_name().to_str().map(str::to_string) else { continue };
        let yml = if cfg!(windows) { name.to_lowercase().ends_with(".yml") } else { name.ends_with(".yml") };
        if !yml || !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        let Ok(bytes) = std::fs::read(entry.path()) else {
            eprintln!("Error reading custom user agent regex files, falling back to builtin regex files");
            break;
        };
        let parsed = std::str::from_utf8(&bytes)
            .map_err(|e| e.to_string())
            .and_then(|text| UserAgentParser::new(text, DEVICE_TYPE_REGEXES))
            .map_err(|e| format!("error parsing regular expression file [{}]: {e}", entry.path().display()))?;
        parsers.insert(name, parsed);
    }
    Ok(())
}

/// UserAgentParserRegistry.getParser
fn parser(name: &str) -> Result<Option<&'static UserAgentParser>, EsException> {
    if name == DEFAULT_PARSER_NAME {
        return default_parser().map(Some);
    }
    Ok(CUSTOM_PARSERS.get().and_then(|parsers| parsers.get(name)))
}

/// The registry's default parser, built from the bundled regex files on
/// first use (Elasticsearch builds it at node startup).
fn default_parser() -> Result<&'static UserAgentParser, EsException> {
    static PARSER: OnceLock<Result<UserAgentParser, String>> = OnceLock::new();
    PARSER
        .get_or_init(|| UserAgentParser::new(REGEXES, DEVICE_TYPE_REGEXES))
        .as_ref()
        .map_err(|e| EsException::java("elasticsearch_parse_exception", format!("error parsing regular expression file: {e}")))
}

// ------------------------------------------------------------ processor

/// UserAgentProcessor.Property, in its declaration (EnumSet) order
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Property {
    Name,
    Os,
    Device,
    Original,
    Version,
}

const PROPERTIES: [(&str, Property); 5] =
    [("NAME", Property::Name), ("OS", Property::Os), ("DEVICE", Property::Device), ("ORIGINAL", Property::Original), ("VERSION", Property::Version)];

#[derive(Debug)]
pub(crate) struct UserAgentProcessor {
    field: String,
    parser: &'static UserAgentParser,
    target_field: String,
    properties: Vec<Property>,
    extract_device_type: bool,
    ignore_missing: bool,
}

/// UserAgentProcessor.Factory.create
pub(crate) fn create_user_agent(tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
    let field = read_string(Some(TYPE), tag, config, "field")?;
    let target_field = read_optional_string(Some(TYPE), tag, config, "target_field")?.unwrap_or_else(|| "user_agent".into());
    let regex_file = read_optional_string(Some(TYPE), tag, config, "regex_file")?.unwrap_or_else(|| DEFAULT_PARSER_NAME.into());
    let property_names = read_optional_list(TYPE, tag, config, "properties")?;
    let extract_device_type = read_boolean(Some(TYPE), tag, config, "extract_device_type", false)?;
    let ignore_missing = read_boolean(Some(TYPE), tag, config, "ignore_missing", false)?;
    let Some(parser) = parser(&regex_file)? else {
        return Err(configuration_exception(
            Some(TYPE),
            tag,
            Some("regex_file"),
            &format!("regex file [{regex_file}] doesn't exist (has to exist at node startup)"),
        ));
    };
    let properties = match property_names {
        None => PROPERTIES.iter().map(|(_, p)| *p).collect(),
        Some(items) => {
            let mut properties: Vec<Property> = Vec::new();
            for name in string_list("properties", items)? {
                // Property.parseProperty: valueOf(name.toUpperCase(ROOT))
                let upper = name.to_uppercase();
                let Some((_, p)) = PROPERTIES.iter().find(|(n, _)| *n == upper) else {
                    return Err(configuration_exception(
                        Some(TYPE),
                        tag,
                        Some("properties"),
                        &format!("illegal property value [{name}]. valid values are [NAME, OS, DEVICE, ORIGINAL, VERSION]"),
                    ));
                };
                if !properties.contains(p) {
                    properties.push(*p);
                }
            }
            properties.sort();
            properties
        }
    };
    Ok(Kind::UserAgent(Box::new(UserAgentProcessor { field, parser, target_field, properties, extract_device_type, ignore_missing })))
}

impl UserAgentProcessor {
    pub(crate) fn processor_type(&self) -> &'static str {
        TYPE
    }

    pub(crate) fn execute(&self, doc: &mut IngestDoc) -> Result<(), EsException> {
        let Some(user_agent) = doc.get_field_string(&self.field, self.ignore_missing)? else {
            if self.ignore_missing {
                return Ok(());
            }
            return Err(EsException::illegal_argument(format!("field [{}] is null, cannot parse user-agent.", self.field)));
        };
        let details = self.parser.parse(&user_agent, self.extract_device_type)?;
        let mut ua_details: Vec<(String, es_data::json::Node)> = Vec::new();
        let obj = |entries: Vec<(&str, String)>| node(JVal::Obj(entries.into_iter().map(|(k, v)| (k.to_string(), string_node(&v))).collect()));
        for property in &self.properties {
            match property {
                Property::Original => ua_details.push(("original".into(), string_node(&user_agent))),
                Property::Name => ua_details.push(("name".into(), string_node(details.name.as_deref().unwrap_or("Other")))),
                Property::Version => {
                    if let Some(version) = &details.version {
                        ua_details.push(("version".into(), string_node(version)));
                    }
                }
                Property::Os => {
                    if let Some(os) = &details.os {
                        let mut entries = vec![("name", os.name.clone())];
                        if let Some(version) = &os.version {
                            entries.push(("version", version.clone()));
                            entries.push(("full", details.os_full.clone().unwrap_or_default()));
                        }
                        ua_details.push(("os".into(), obj(entries)));
                    }
                }
                Property::Device => {
                    let mut entries = Vec::new();
                    match &details.device {
                        Some(device) => {
                            entries.push(("name", device.name.clone()));
                            if self.extract_device_type {
                                // a type is always found when one is asked for
                                entries.push(("type", details.device_type.clone().unwrap_or_default()));
                            }
                        }
                        None => {
                            entries.push(("name", "Other".to_string()));
                            if self.extract_device_type {
                                entries.push(("type", details.device_type.clone().unwrap_or_else(|| "Other".into())));
                            }
                        }
                    }
                    ua_details.push(("device".into(), obj(entries)));
                }
            }
        }
        doc.set_field_value(&self.target_field, node(JVal::Obj(ua_details)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHROME_MAC: &str =
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_9_2) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/33.0.1750.149 Safari/537.36";

    #[test]
    fn bundled_files_compile() {
        let parser = default_parser().expect("the bundled regex files");
        assert!(parser.ua_patterns.len() > 100 && parser.os_patterns.len() > 50 && parser.device_patterns.len() > 50);
    }

    #[test]
    fn chrome_on_mac() {
        // the expectations of 400_useragent_processor.yml
        let details = default_parser().unwrap().parse(CHROME_MAC, true).unwrap();
        assert_eq!(details.name.as_deref(), Some("Chrome"));
        assert_eq!(details.version.as_deref(), Some("33.0.1750.149"));
        let os = details.os.unwrap();
        assert_eq!((os.name.as_str(), os.version.as_deref()), ("Mac OS X", Some("10.9.2")));
        assert_eq!(details.os_full.as_deref(), Some("Mac OS X 10.9.2"));
        assert_eq!(details.device_type.as_deref(), Some("Desktop"));
    }

    #[test]
    fn regex_files_of_a_directory() {
        let dir = std::env::temp_dir().join(format!("cz-uap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub.yml")).unwrap();
        std::fs::write(dir.join("test.yml"), "user_agent_parsers:\n  - regex: '.*'\n    family_replacement: 'Test'\n").unwrap();
        std::fs::write(dir.join("notes.txt"), "not a regex file").unwrap();
        std::fs::write(dir.join("sub.yml").join("inner.yml"), "not read").unwrap();
        let mut parsers = HashMap::new();
        read_regex_files(&dir, &mut parsers).unwrap();
        assert_eq!(parsers.keys().collect::<Vec<_>>(), [&"test.yml".to_string()]);
        let details = parsers["test.yml"].parse(CHROME_MAC, false).unwrap();
        assert_eq!((details.name.as_deref(), details.version, details.os.is_none()), (Some("Test"), None, true));
        std::fs::write(dir.join("bad.yml"), "something: else\n").unwrap();
        let err = read_regex_files(&dir, &mut HashMap::new()).unwrap_err();
        assert!(err.contains("not a valid regular expression file"), "{err}");
        std::fs::remove_dir_all(&dir).unwrap();
        read_regex_files(&dir, &mut parsers).unwrap();
    }

    #[test]
    fn versions() {
        let s = |v: &str| Some(v.to_string());
        assert_eq!(version_to_string(s("1"), s("2"), None, s("4")), s("1.2"));
        assert_eq!(version_to_string(s(""), s("2"), None, None), None);
        assert_eq!(version_to_string(s("1"), s(""), s("3"), None), s("1"));
    }
}
