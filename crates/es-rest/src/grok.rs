// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   libs/grok/src/main/java/org/elasticsearch/grok/Grok.java
//   libs/grok/src/main/java/org/elasticsearch/grok/PatternBank.java
//   libs/grok/src/main/java/org/elasticsearch/grok/GrokBuiltinPatterns.java
//   libs/grok/src/main/java/org/elasticsearch/grok/GrokCaptureConfig.java
//   libs/grok/src/main/java/org/elasticsearch/grok/GrokCaptureType.java
//   libs/grok/src/main/java/org/elasticsearch/grok/GrokCaptureExtracter.java
//   libs/grok/src/main/java/org/elasticsearch/grok/MatcherWatchdog.java
//   modules/ingest-common/src/main/java/org/elasticsearch/ingest/common/GrokProcessor.java
//   modules/ingest-common/src/main/java/org/elasticsearch/ingest/common/GrokProcessorGetAction.java
//   server/src/main/java/org/elasticsearch/ingest/IngestSettings.java (GROK_WATCHDOG_MAX_EXECUTION_TIME)
//
// Grok: a pattern whose %{NAME:field:type} references are expanded from a
// bank of named patterns into one Oniguruma regular expression with named
// groups, matched against a field; each named group that took part in the
// match is a captured field, converted to its type.
//
// The expression is compiled and matched by cr_java_regex::onig, an
// engine written clean-room to the behaviour of the one Elasticsearch
// embeds (specs/joni-regex). JVM artifacts: the lazy static banks and
// their synchronization (a OnceLock here), the boxing-avoiding native
// extracters (a capture is converted where it is read), the warning
// callback of the regex library (Elasticsearch only logs it).

use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use cr_java_regex::onig::{self, Regex};
use es_data::java_fmt::{java_double, java_float, java_parse_double, java_parse_float, JavaNumberError};
use es_data::json::{JVal, Node as JNode};
use es_index::errors::EsException;

use crate::ingest::{configuration_exception, read_boolean, read_string, ConfigMap};
use crate::ingest_doc::{class_name, node, string_node, IngestDoc};
use crate::ingest_parse::{read_optional_list, string_list};
use crate::ingest_pipeline::Kind;

pub(crate) const TYPE: &str = "grok";
const PATTERN_MATCH_KEY: &str = "_ingest._grok_match_index";
const ECS_COMPATIBILITY_DISABLED: &str = "disabled";
const ECS_COMPATIBILITY_V1: &str = "v1";
const MAX_TO_REGEX_ITERATIONS: usize = 100_000;

/// `ingest.grok.watchdog.max_execution_time`, its default
pub(crate) const DEFAULT_MAX_EXECUTION_TIME_MILLIS: i64 = 1000;

// ------------------------------------------------------------ PatternBank

/// A pattern definition as the bank's Map<String, String> holds it: a
/// configured value that is not a string is held unchecked until read.
#[derive(Debug, Clone)]
pub(crate) enum Definition {
    Pattern(String),
    /// a value of this Java class
    NotAString(&'static str),
    Null,
}

/// PatternBank: named patterns in the order they were given.
#[derive(Debug, Clone)]
pub(crate) struct PatternBank {
    entries: Vec<(String, String)>,
    index: HashMap<String, usize>,
    /// the definitions that are not strings, by name
    unchecked: HashMap<String, Definition>,
}

/// The ClassCastException of reading a value of another class as a String.
fn not_a_string(class: &str) -> String {
    format!("class {class} cannot be cast to class java.lang.String ({class} and java.lang.String are in module java.base of loader 'bootstrap')")
}

impl PatternBank {
    /// new PatternBank(bank): checked for circular references.
    fn new(entries: Vec<(String, String)>, unchecked: HashMap<String, Definition>) -> Result<PatternBank, String> {
        let index = entries.iter().enumerate().map(|(i, (k, _))| (k.clone(), i)).collect();
        let bank = PatternBank { entries, index, unchecked };
        bank.forbid_circular_references()?;
        Ok(bank)
    }

    pub(crate) fn get(&self, name: &str) -> Option<&str> {
        if self.unchecked.contains_key(name) {
            return None;
        }
        self.index.get(name).map(|&i| self.entries[i].1.as_str())
    }

    pub(crate) fn entries(&self) -> &[(String, String)] {
        &self.entries
    }

    /// extendWith: the extra patterns put over these (a name already
    /// here keeps its place and takes the new pattern).
    fn extend_with(&self, extra: Vec<(String, Definition)>) -> Result<PatternBank, String> {
        if extra.is_empty() {
            return Ok(self.clone());
        }
        let mut entries = self.entries.clone();
        let mut index = self.index.clone();
        let mut unchecked = self.unchecked.clone();
        for (k, v) in extra {
            let text = match v {
                Definition::Pattern(p) => {
                    unchecked.remove(&k);
                    p
                }
                other => {
                    unchecked.insert(k.clone(), other);
                    String::new()
                }
            };
            match index.get(&k) {
                Some(&i) => entries[i].1 = text,
                None => {
                    index.insert(k.clone(), entries.len());
                    entries.push((k, text));
                }
            }
        }
        PatternBank::new(entries, unchecked)
    }

    /// forbidCircularReferences: a depth-first walk from every pattern,
    /// failing on a path that comes back to where it started.
    fn forbid_circular_references(&self) -> Result<(), String> {
        let mut all_visited: std::collections::HashSet<String> = Default::default();
        let mut visited_more_than_once: std::collections::HashSet<String> = Default::default();
        for (start, _) in &self.entries {
            if !visited_more_than_once.contains(start) && all_visited.contains(start) {
                continue;
            }
            // insertion-ordered: a Vec with a membership set
            let mut visited_from_start: Vec<String> = Vec::new();
            let mut visited_set: std::collections::HashSet<String> = Default::default();
            // each level: the neighbours of the first live node of the level below
            let mut stack: Vec<Vec<Option<String>>> = vec![vec![Some(start.clone())]];
            let mut unwinding = false;
            while let Some(level) = stack.last() {
                let first = first_live(level);
                let current = level[first].clone().unwrap_or_default();
                let mut end_of_path = false;
                if unwinding {
                    end_of_path = true;
                } else if *start == current && stack.len() > 1 {
                    let path: Vec<String> = stack.iter().map(|l| l[first_live(l)].clone().unwrap_or_default()).collect();
                    return Err(format!("circular reference detected: {}", path.join("->")));
                } else if visited_set.contains(&current) {
                    visited_more_than_once.insert(current);
                    end_of_path = true;
                } else {
                    visited_set.insert(current.clone());
                    visited_from_start.push(current.clone());
                    let neighbours = self.pattern_names_for_pattern(&current)?;
                    if neighbours.is_empty() {
                        end_of_path = true;
                    } else {
                        stack.push(neighbours.into_iter().map(Some).collect());
                    }
                }
                if end_of_path {
                    let level = stack.last_mut().expect("a level");
                    if first == level.len() - 1 {
                        stack.pop();
                        unwinding = true;
                    } else {
                        level[first] = None;
                        unwinding = false;
                    }
                } else {
                    unwinding = false;
                }
            }
            all_visited.extend(visited_from_start);
        }
        Ok(())
    }

    /// getPatternNamesForPattern: the names a pattern references, each
    /// once, in order; a reference to a pattern not in the bank fails.
    fn pattern_names_for_pattern(&self, name: &str) -> Result<Vec<String>, String> {
        match self.unchecked.get(name) {
            Some(Definition::NotAString(class)) => return Err(not_a_string(class)),
            Some(_) => return Err(r#"Cannot invoke "String.indexOf(String)" because "pattern" is null"#.into()),
            None => {}
        }
        let pattern = self.get(name).unwrap_or_default();
        let mut references: Vec<String> = Vec::new();
        let mut from = 0;
        while let Some(i) = pattern[from..].find("%{").map(|i| i + from) {
            let begin = i + 2;
            let bracket = pattern[begin..].find('}').map(|j| j + begin);
            let colon = pattern[begin..].find(':').map(|j| j + begin);
            let end = match (bracket, colon) {
                (Some(b), None) => b,
                (None, Some(c)) => c,
                (Some(b), Some(c)) => b.min(c),
                (None, None) => return Err(format!("pattern [{pattern}] has an invalid syntax")),
            };
            let other = &pattern[begin..end];
            if !references.iter().any(|r| r == other) {
                references.push(other.to_string());
                if let Some(Definition::NotAString(class)) = self.unchecked.get(other) {
                    return Err(not_a_string(class));
                }
                if self.get(other).is_none() {
                    return Err(format!("pattern [{name}] is referencing a non-existent pattern [{other}]"));
                }
            }
            from = i + 1;
        }
        Ok(references)
    }
}

fn first_live(level: &[Option<String>]) -> usize {
    level.iter().position(Option::is_some).unwrap_or(0)
}

// ------------------------------------------------------------ GrokBuiltinPatterns

macro_rules! pattern_files {
    ($dir:literal, [$($name:literal),*]) => {
        &[$(($name, include_str!(concat!("../grok-patterns/", $dir, "/", $name)))),*]
    };
}

const LEGACY_FILES: &[(&str, &str)] = pattern_files!(
    "legacy",
    [
        "aws", "bacula", "bind", "bro", "exim", "firewalls", "grok-patterns", "haproxy", "httpd", "java", "junos",
        "linux-syslog", "maven", "mcollective-patterns", "mongodb", "nagios", "postgresql", "rails", "redis", "ruby",
        "squid"
    ]
);

const ECS_V1_FILES: &[(&str, &str)] = pattern_files!(
    "ecs-v1",
    [
        "aws", "bacula", "bind", "bro", "exim", "firewalls", "grok-patterns", "haproxy", "httpd", "java", "junos",
        "linux-syslog", "maven", "mcollective", "mongodb", "nagios", "postgresql", "rails", "redis", "ruby", "squid",
        "zeek"
    ]
);

/// GrokBuiltinPatterns.get(ecsCompatibility)
pub(crate) fn builtin_patterns(ecs_v1: bool) -> &'static PatternBank {
    static LEGACY: OnceLock<PatternBank> = OnceLock::new();
    static ECS_V1: OnceLock<PatternBank> = OnceLock::new();
    let (cell, files) = if ecs_v1 { (&ECS_V1, ECS_V1_FILES) } else { (&LEGACY, LEGACY_FILES) };
    cell.get_or_init(|| {
        let mut entries: Vec<(String, String)> = Vec::new();
        let mut index: HashMap<String, usize> = HashMap::new();
        for (_, text) in files {
            load_patterns_from_file(text, &mut entries, &mut index);
        }
        PatternBank::new(entries, HashMap::new()).expect("the built-in patterns have no circular references")
    })
}

fn is_valid_ecs_compatibility_mode(mode: &str) -> bool {
    mode == ECS_COMPATIBILITY_DISABLED || mode == ECS_COMPATIBILITY_V1
}

/// loadPatternsFromFile: per line (BufferedReader.readLine), leading
/// white space (Java's \s) removed, comments and empty lines skipped, the
/// name and the pattern split at the first run of white space; a name
/// given again keeps its place and takes the later pattern.
fn load_patterns_from_file(text: &str, entries: &mut Vec<(String, String)>, index: &mut HashMap<String, usize>) {
    let is_ws = |c: char| matches!(c, ' ' | '\t' | '\n' | '\u{b}' | '\u{c}' | '\r');
    for line in text.split('\n').flat_map(|l| l.split('\r')) {
        let trimmed = line.trim_start_matches(is_ws);
        if trimmed.starts_with('#') || trimmed.is_empty() {
            continue;
        }
        let Some(cut) = trimmed.find(is_ws) else { continue };
        let name = &trimmed[..cut];
        let pattern = trimmed[cut..].trim_start_matches(is_ws);
        match index.get(name) {
            Some(&i) => entries[i].1 = pattern.to_string(),
            None => {
                index.insert(name.to_string(), entries.len());
                entries.push((name.to_string(), pattern.to_string()));
            }
        }
    }
}

// ------------------------------------------------------------ Grok

/// GrokCaptureType
#[derive(Debug, Clone, Copy, PartialEq)]
enum CaptureType {
    String,
    Integer,
    Long,
    Float,
    Double,
    Boolean,
}

impl CaptureType {
    fn from_string(s: &str) -> CaptureType {
        match s {
            "int" => CaptureType::Integer,
            "long" => CaptureType::Long,
            "float" => CaptureType::Float,
            "double" => CaptureType::Double,
            "boolean" => CaptureType::Boolean,
            _ => CaptureType::String,
        }
    }

    /// The captured text converted, as an object of its Java class.
    fn convert_typed(self, s: &str) -> Result<Captured, EsException> {
        let format = |m: String| EsException::java("number_format_exception", m);
        let input = || format(format!("For input string: \"{s}\""));
        let number = |e: JavaNumberError| match e {
            JavaNumberError::Format(m) => format(m),
            JavaNumberError::Unsupported(m) => EsException::not_supported(format!("grok cannot convert a {m} yet")),
        };
        Ok(match self {
            CaptureType::String => Captured::Str(s.to_string()),
            CaptureType::Integer => Captured::Int(crate::ingest_doc::java_parse_int(s).ok_or_else(input)?),
            CaptureType::Long => Captured::Long(crate::rest::java_parse_long(s).ok_or_else(input)?),
            CaptureType::Float => Captured::Float(java_parse_float(s).map_err(number)?),
            CaptureType::Double => Captured::Double(java_parse_double(s).map_err(number)?),
            CaptureType::Boolean => Captured::Bool(s.eq_ignore_ascii_case("true")),
        })
    }

    /// The captured text converted (Integer.parseInt, Long.parseLong,
    /// Float.parseFloat, Double.parseDouble, Boolean.parseBoolean).
    fn convert(self, s: &str) -> Result<JNode, EsException> {
        let format = |m: String| EsException::java("number_format_exception", m);
        let input = || format(format!("For input string: \"{s}\""));
        let number = |e: JavaNumberError| match e {
            JavaNumberError::Format(m) => format(m),
            JavaNumberError::Unsupported(m) => EsException::not_supported(format!("grok cannot convert a {m} yet")),
        };
        Ok(match self {
            CaptureType::String => string_node(s),
            CaptureType::Integer => {
                let v = crate::ingest_doc::java_parse_int(s).ok_or_else(input)?;
                node(JVal::Num { raw: v.to_string(), is_int: true })
            }
            CaptureType::Long => {
                let v = crate::rest::java_parse_long(s).ok_or_else(input)?;
                node(JVal::Num { raw: v.to_string(), is_int: true })
            }
            CaptureType::Float => non_finite_as_string(java_float(java_parse_float(s).map_err(number)?)),
            CaptureType::Double => non_finite_as_string(java_double(java_parse_double(s).map_err(number)?)),
            CaptureType::Boolean => node(JVal::Bool(s.eq_ignore_ascii_case("true"))),
        })
    }
}

/// A captured value as grok.captures gives it to a script: a String,
/// Integer, Long, Float, Double or Boolean, or the list of a name's
/// values when it is captured more than once.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Captured {
    Str(String),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    Bool(bool),
    List(Vec<Captured>),
}

/// A Float or Double in the document: Jackson writes one that is not
/// finite as a string.
fn non_finite_as_string(text: String) -> JNode {
    if text == "NaN" || text.ends_with("Infinity") {
        string_node(&text)
    } else {
        node(JVal::Num { raw: text, is_int: false })
    }
}

/// GrokCaptureConfig: a named group's field name and type (the group's
/// name split at ':' — pattern, field, type) and the numbers of the
/// groups that carry the name.
#[derive(Debug, Clone)]
struct CaptureConfig {
    name: String,
    ty: CaptureType,
    groups: Vec<usize>,
}

impl CaptureConfig {
    fn new(group_name: &str, groups: Vec<usize>) -> CaptureConfig {
        // String.split(":"): trailing empty strings removed
        let mut parts: Vec<&str> = group_name.split(':').collect();
        while parts.last() == Some(&"") {
            parts.pop();
        }
        let name = match parts.len() {
            0 => "",
            1 => parts[0],
            _ => parts[1],
        };
        let ty = if parts.len() == 3 { CaptureType::from_string(parts[2]) } else { CaptureType::String };
        CaptureConfig { name: name.to_string(), ty, groups }
    }
}

/// Grok: the expanded, compiled expression and what it captures.
#[derive(Debug)]
pub(crate) struct Grok {
    regex: Regex,
    captures: Vec<CaptureConfig>,
    /// MatcherWatchdog: the matcher's time limit (negative: none)
    max_execution_millis: i64,
}

/// The expression that finds a %{...} reference in a grok pattern.
const GROK_PATTERN: &str = concat!(
    "%\\{",
    "(?<name>",
    "(?<pattern>[A-z0-9]+)",
    "(?::(?<subname>[[:alnum:]@\\[\\]_:.-]+))?",
    ")",
    "(?:=(?<definition>",
    "(?:[^{}]+|\\.+)+",
    ")",
    ")?",
    "\\}"
);

fn grok_pattern_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| Regex::new(GROK_PATTERN).expect("the grok reference expression compiles"))
}

impl Grok {
    pub(crate) fn new(bank: &PatternBank, grok_pattern: &str, max_execution_millis: i64) -> Result<Grok, GrokError> {
        let expression = to_regex(bank, grok_pattern, max_execution_millis)?;
        let regex = Regex::new(&expression).map_err(GrokError::Regex)?;
        let captures = regex.names().iter().map(|(name, groups)| CaptureConfig::new(name, groups.clone())).collect();
        Ok(Grok { regex, captures, max_execution_millis })
    }

    fn deadline(&self) -> Option<Instant> {
        // a limit of 0 still lets the matcher run until its first check
        (self.max_execution_millis >= 0).then(|| Instant::now() + Duration::from_millis(self.max_execution_millis as u64))
    }

    /// captures(text): the captured fields in the order of the
    /// expression's names, a field captured more than once a list; none
    /// when the expression does not match.
    pub(crate) fn captures(&self, text: &str) -> Result<Option<Vec<(String, JNode)>>, EsException> {
        let found = self.regex.search(text, self.deadline()).map_err(|onig::Interrupted| self.interrupted())?;
        let Some(spans) = found else {
            return Ok(None);
        };
        let mut result: Vec<(String, JNode)> = Vec::new();
        for config in &self.captures {
            for &group in &config.groups {
                let Some((start, end)) = spans.get(group).copied().flatten() else { continue };
                let value = config.ty.convert(&text[start..end])?;
                match result.iter_mut().find(|(k, _)| *k == config.name) {
                    Some((_, JNode { val: JVal::Arr(items), .. })) => items.push(value),
                    Some((_, existing)) => {
                        let first = std::mem::replace(existing, node(JVal::Null));
                        *existing = node(JVal::Arr(vec![first, value]));
                    }
                    None => result.push((config.name.clone(), value)),
                }
            }
        }
        Ok(Some(result))
    }

    /// captures(text) with the values as their Java objects (a script's
    /// grok(...).extract(text)).
    pub(crate) fn captures_typed(&self, text: &str) -> Result<Option<Vec<(String, Captured)>>, EsException> {
        let found = self.regex.search(text, self.deadline()).map_err(|onig::Interrupted| self.interrupted())?;
        let Some(spans) = found else {
            return Ok(None);
        };
        let mut result: Vec<(String, Captured)> = Vec::new();
        for config in &self.captures {
            for &group in &config.groups {
                let Some((start, end)) = spans.get(group).copied().flatten() else { continue };
                let value = config.ty.convert_typed(&text[start..end])?;
                match result.iter_mut().find(|(k, _)| *k == config.name) {
                    Some((_, Captured::List(items))) => items.push(value),
                    Some((_, existing)) => {
                        let first = std::mem::replace(existing, Captured::List(Vec::new()));
                        *existing = Captured::List(vec![first, value]);
                    }
                    None => result.push((config.name.clone(), value)),
                }
            }
        }
        Ok(Some(result))
    }

    /// The regex engine's warnings about the expanded expression.
    pub(crate) fn warnings(&self) -> &[String] {
        self.regex.warnings()
    }

    fn interrupted(&self) -> EsException {
        EsException {
            status: 500,
            ..EsException::java(
                "runtime_exception",
                format!("grok pattern matching was interrupted after [{}] ms", self.max_execution_millis),
            )
        }
    }
}

/// Why a grok pattern does not compile: the message Elasticsearch puts
/// after "Invalid regex pattern found in: [...]. ", or a regex construct
/// this port does not handle.
#[derive(Debug)]
pub(crate) enum GrokError {
    Message(String),
    Regex(onig::CompileError),
}

/// toRegex: each %{NAME}, %{NAME:field} or %{NAME:field:type} reference,
/// leftmost first, replaced by its pattern — a named group when a field
/// is named, a plain group otherwise — until none is left; the patterns
/// put in are expanded in turn.
fn to_regex(bank: &PatternBank, grok_pattern: &str, max_execution_millis: i64) -> Result<String, GrokError> {
    let finder = grok_pattern_regex();
    let names = finder.names();
    let group = |n: &str| names.iter().find(|(k, _)| k == n).map(|(_, g)| g[0]).unwrap_or(0);
    let (g_name, g_pattern, g_subname) = (group("name"), group("pattern"), group("subname"));
    let mut res = String::new();
    let mut grok_pattern = grok_pattern.to_string();
    for _ in 0..MAX_TO_REGEX_ITERATIONS {
        let deadline = (max_execution_millis >= 0).then(|| Instant::now() + Duration::from_millis(max_execution_millis as u64));
        let found = finder.search(&grok_pattern, deadline).map_err(|onig::Interrupted| {
            GrokError::Message(format!("grok pattern matching was interrupted after [{max_execution_millis}] ms"))
        })?;
        let Some(spans) = found else {
            res.push_str(&grok_pattern);
            return Ok(res);
        };
        let text = |g: usize| spans.get(g).copied().flatten().map(|(s, e)| grok_pattern[s..e].to_string());
        let (start, end) = spans[0].expect("a match spans group 0");
        let named_ref = text(g_name).unwrap_or_default();
        let sub_name = text(g_subname);
        let pattern_name = text(g_pattern).unwrap_or_default();
        let Some(pattern) = bank.get(&pattern_name) else {
            return Err(GrokError::Message(format!("Unable to find pattern [{pattern_name}] in Grok's pattern dictionary")));
        };
        if pattern.contains(&format!("%{{{pattern_name}}}")) || pattern.contains(&format!("%{{{pattern_name}:")) {
            return Err(GrokError::Message(format!("circular reference in pattern back [{pattern_name}]")));
        }
        let grok_part = if sub_name.is_some() { format!("(?<{named_ref}>{pattern})") } else { format!("(?:{pattern})") };
        res.push_str(&grok_pattern[..start]);
        grok_pattern = format!("{grok_part}{}", &grok_pattern[end..]);
    }
    Err(GrokError::Message("Can not convert grok patterns to regular expression".into()))
}

/// Grok.combinePatterns: several patterns as alternatives, each a plain
/// group, or, to trace which matched, a group named by the key and the
/// pattern's index.
fn combine_patterns(patterns: &[String], trace_match_key: Option<&str>) -> String {
    if patterns.len() <= 1 {
        return patterns.first().cloned().unwrap_or_default();
    }
    let wrapped: Vec<String> = patterns
        .iter()
        .enumerate()
        .map(|(i, p)| match trace_match_key {
            Some(key) => format!("(?<{key}.{i}>{p})"),
            None => format!("(?:{p})"),
        })
        .collect();
    wrapped.join("|")
}

// ------------------------------------------------------------ GrokProcessor

#[derive(Debug)]
pub(crate) struct GrokProcessor {
    field: String,
    patterns: Vec<String>,
    grok: Grok,
    trace_match: bool,
    ignore_missing: bool,
    validate_only: bool,
}

/// GrokProcessor.Factory.create
pub(crate) fn create_grok(tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
    let field = read_string(Some(TYPE), tag, config, "field")?;
    // ConfigurationUtils.readList: required
    let Some(items) = read_optional_list(TYPE, tag, config, "patterns")? else {
        return Err(configuration_exception(Some(TYPE), tag, Some("patterns"), "required property is missing"));
    };
    let patterns = string_list("patterns", items)?;
    let trace_match = read_boolean(Some(TYPE), tag, config, "trace_match", false)?;
    let ignore_missing = read_boolean(Some(TYPE), tag, config, "ignore_missing", false)?;
    let validate_only = read_boolean(Some(TYPE), tag, config, "validate_only", false)?;
    let ecs_compatibility = crate::ingest_parse::read_string_or(TYPE, tag, config, "ecs_compatibility", ECS_COMPATIBILITY_DISABLED)?;
    if !is_valid_ecs_compatibility_mode(&ecs_compatibility) {
        return Err(configuration_exception(
            Some(TYPE),
            tag,
            Some("ecs_compatibility"),
            &format!("unsupported mode '{ecs_compatibility}'"),
        ));
    }
    if patterns.is_empty() {
        return Err(configuration_exception(Some(TYPE), tag, Some("patterns"), "List of patterns must not be empty"));
    }
    let definitions = read_pattern_definitions(tag, config)?;
    let invalid = |message: String| {
        configuration_exception(
            Some(TYPE),
            tag,
            Some("patterns"),
            &format!("Invalid regex pattern found in: [{}]. {message}", patterns.join(", ")),
        )
    };
    let bank = builtin_patterns(ecs_compatibility == ECS_COMPATIBILITY_V1).extend_with(definitions).map_err(&invalid)?;
    let combined = combine_patterns(&patterns, trace_match.then_some(PATTERN_MATCH_KEY));
    let grok = match Grok::new(&bank, &combined, max_execution_millis()) {
        Ok(grok) => grok,
        Err(GrokError::Message(m)) => return Err(invalid(m)),
        Err(GrokError::Regex(onig::CompileError::Unsupported(what))) => {
            return Err(EsException::not_supported(format!("grok patterns using {what} are not supported yet")))
        }
        Err(GrokError::Regex(e)) => return Err(invalid(e.message().to_string())),
    };
    Ok(Kind::Grok(Box::new(GrokProcessor { field, patterns, grok, trace_match, ignore_missing, validate_only })))
}

/// ConfigurationUtils.readOptionalMap of pattern_definitions, the
/// HashMap the configuration was parsed into, in its iteration order (the
/// order extendWith puts them in): read as the Map<String, String> the
/// bank takes, a value that is not a string fails where the bank reads it.
fn read_pattern_definitions(tag: Option<&str>, config: &mut ConfigMap) -> Result<Vec<(String, Definition)>, EsException> {
    let entries = match config.remove("pattern_definitions") {
        None | Some(JNode { val: JVal::Null, .. }) => return Ok(Vec::new()),
        Some(JNode { val: JVal::Obj(entries), .. }) => entries,
        Some(other) => {
            return Err(configuration_exception(
                Some(TYPE),
                tag,
                Some("pattern_definitions"),
                &format!("property isn't a map, but of type [{}]", crate::ingest::class_of(other)),
            ))
        }
    };
    let keys: Vec<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
    Ok(core_codec_lucene::java_hash::hash_map_order(&keys)
        .into_iter()
        .map(|i| {
            let (k, v) = &entries[i];
            let definition = match &v.val {
                JVal::Str(s) => Definition::Pattern(s.clone()),
                JVal::Null => Definition::Null,
                _ => Definition::NotAString(class_name(v)),
            };
            (k.clone(), definition)
        })
        .collect())
}

/// ingest.grok.watchdog.max_execution_time: the node setting's default
/// (the node settings of the ingest service are not read yet).
fn max_execution_millis() -> i64 {
    DEFAULT_MAX_EXECUTION_TIME_MILLIS
}

impl GrokProcessor {
    pub(crate) fn processor_type(&self) -> &'static str {
        TYPE
    }

    /// GrokProcessor.execute
    pub(crate) fn execute(&self, doc: &mut IngestDoc) -> Result<(), EsException> {
        let Some(value) = doc.get_field_string(&self.field, self.ignore_missing)? else {
            if self.ignore_missing {
                return Ok(());
            }
            return Err(EsException::illegal_argument(format!("field [{}] is null, cannot process it.", self.field)));
        };
        let Some(matches) = self.grok.captures(&value)? else {
            return Err(EsException::illegal_argument(format!(
                "Provided Grok expressions do not match field value: [{value}]"
            )));
        };
        if !self.validate_only {
            for (k, v) in matches {
                doc.set_field_value(&k, v)?;
            }
        }
        if self.trace_match {
            if self.patterns.len() > 1 {
                // the map the alternative's named group put under the key
                // (a HashMap of one entry: the alternative that matched)
                let first = match doc.get_field_value(PATTERN_MATCH_KEY, false)? {
                    Some(JNode { val: JVal::Obj(entries), .. }) => entries.first().map(|(k, _)| k.clone()),
                    Some(other) => {
                        return Err(EsException {
                            status: 500,
                            ..EsException::java(
                                "class_cast_exception",
                                format!(
                                    "class {} cannot be cast to class java.util.HashMap",
                                    class_name(&other)
                                ),
                            )
                        })
                    }
                    None => None,
                };
                if let Some(index) = first {
                    doc.set_field_value(PATTERN_MATCH_KEY, string_node(&index))?;
                }
            } else {
                doc.set_field_value(PATTERN_MATCH_KEY, string_node("0"))?;
            }
        }
        Ok(())
    }
}

// ------------------------------------------------------------ GrokProcessorGetAction

/// GET /_ingest/processor/grok: the built-in patterns of an ECS
/// compatibility mode, in the bank's order or sorted by name (`s`).
pub(crate) fn get_patterns(req: &crate::rest::RestRequest) -> Result<crate::http::Response, EsException> {
    let sorted = req.param_as_bool("s", false)?;
    let ecs_compatibility = req.param("ecs_compatibility").unwrap_or_else(|| ECS_COMPATIBILITY_DISABLED.to_string());
    if !is_valid_ecs_compatibility_mode(&ecs_compatibility) {
        return Err(EsException::illegal_argument(format!("unsupported ECS compatibility mode [{ecs_compatibility}]")));
    }
    req.finish_prepare()?;
    let bank = builtin_patterns(ecs_compatibility == ECS_COMPATIBILITY_V1);
    let mut entries: Vec<&(String, String)> = bank.entries().iter().collect();
    if sorted {
        // TreeMap: String.compareTo, by UTF-16 units
        entries.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
    }
    let mut b = es_index::stats::XContentBuilder::new(req.human());
    b.start_object(None);
    b.start_object(Some("patterns"));
    for (k, v) in entries {
        b.field_str(k, v);
    }
    b.end_object();
    b.end_object();
    Ok(crate::http::Response::json(200, b.into_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bank(entries: &[(&str, &str)]) -> Result<PatternBank, String> {
        PatternBank::new(entries.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), HashMap::new())
    }

    #[test]
    fn builtin_banks_load() {
        let legacy = builtin_patterns(false);
        assert_eq!(legacy.entries().len(), 320);
        assert_eq!(legacy.get("PATH"), Some("(?:%{UNIXPATH}|%{WINPATH})"));
        assert_eq!(legacy.entries()[0].0, "S3_REQUEST_LINE");
        assert!(builtin_patterns(true).get("ZEEK_HTTP").is_some());
    }

    #[test]
    fn circular_references_are_found() {
        assert_eq!(bank(&[("A", "%{B}"), ("B", "%{A}")]).unwrap_err(), "circular reference detected: A->B->A");
        assert_eq!(bank(&[("A", "%{A}")]).unwrap_err(), "circular reference detected: A->A");
        assert_eq!(bank(&[("A", "%{B:x}"), ("B", "%{C}"), ("C", "%{B}")]).unwrap_err(), "circular reference detected: B->C->B");
        assert_eq!(bank(&[("A", "%{NOPE}")]).unwrap_err(), "pattern [A] is referencing a non-existent pattern [NOPE]");
        assert_eq!(bank(&[("A", "%{B")]).unwrap_err(), "pattern [%{B] has an invalid syntax");
        assert!(bank(&[("A", "%{B} %{B}"), ("B", "x"), ("C", "%{A}%{B}")]).is_ok());
    }

    #[test]
    fn capture_names_split_at_colons() {
        let c = CaptureConfig::new("NUMBER:val:float", vec![1]);
        assert_eq!((c.name.as_str(), c.ty), ("val", CaptureType::Float));
        let c = CaptureConfig::new("WORD:a:b:c", vec![1]);
        assert_eq!((c.name.as_str(), c.ty), ("a", CaptureType::String));
        let c = CaptureConfig::new("m", vec![1]);
        assert_eq!((c.name.as_str(), c.ty), ("m", CaptureType::String));
        let c = CaptureConfig::new("WORD:a:", vec![1]);
        assert_eq!((c.name.as_str(), c.ty), ("a", CaptureType::String));
    }

    #[test]
    fn grok_expands_and_captures() {
        let b = builtin_patterns(false);
        let g = Grok::new(b, "%{NUMBER:val:float} %{NUMBER:status:int} <%{WORD:msg}>", 1000).unwrap();
        let got = g.captures("123.42 400 <foo>").unwrap().unwrap();
        let rendered: Vec<String> = got.iter().map(|(k, v)| format!("{k}={}", crate::ingest::java_to_string(v))).collect();
        assert_eq!(rendered, ["val=123.42", "status=400", "msg=foo"]);
        assert!(g.captures("nope").unwrap().is_none());
        let g = Grok::new(b, "%{WORD:a} %{WORD:a}", 1000).unwrap();
        let got = g.captures("x y").unwrap().unwrap();
        assert_eq!(crate::ingest::java_to_string(&got[0].1), "[x, y]");
        assert!(matches!(Grok::new(b, "%{NOPE:a}", 1000), Err(GrokError::Message(m)) if m == "Unable to find pattern [NOPE] in Grok's pattern dictionary"));
    }

    /// Every built-in pattern compiles as on the reference node, where
    /// eight of the ECS bank's do not (specs/joni-regex/probes/bank-es.txt).
    #[test]
    fn builtin_patterns_compile_as_on_the_reference() {
        let expected = include_str!("../../../specs/joni-regex/probes/bank-es.txt");
        let mut lines = 0;
        for line in expected.lines() {
            let (mode, rest) = line.split_once(' ').unwrap();
            let (name, outcome) = rest.split_once(": ").unwrap();
            let b = builtin_patterns(mode == "v1");
            let got = match Grok::new(b, &format!("%{{{name}}}"), 1000) {
                Ok(_) => "ok".to_string(),
                Err(GrokError::Message(m)) => format!("[patterns] Invalid regex pattern found in: [%{{{name}}}]. {m}"),
                Err(GrokError::Regex(e)) if e.exception().is_some() => {
                    format!("[patterns] Invalid regex pattern found in: [%{{{name}}}]. {}", e.message())
                }
                Err(e) => format!("{e:?}"),
            };
            assert_eq!(got, outcome, "{mode} {name}");
            lines += 1;
        }
        assert_eq!(lines, 320 + 363);
    }

    #[test]
    fn patterns_combine() {
        let p = vec!["a".to_string(), "b".to_string()];
        assert_eq!(combine_patterns(&p, None), "(?:a)|(?:b)");
        assert_eq!(combine_patterns(&p, Some(PATTERN_MATCH_KEY)), "(?<_ingest._grok_match_index.0>a)|(?<_ingest._grok_match_index.1>b)");
        assert_eq!(combine_patterns(&p[..1], Some(PATTERN_MATCH_KEY)), "a");
    }
}
