// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   test/yaml-rest-runner/src/main/java/org/elasticsearch/test/rest/yaml/section/ClientYamlTestSuite.java
//   test/yaml-rest-runner/src/main/java/org/elasticsearch/test/rest/yaml/section/ClientYamlTestSection.java
//   test/yaml-rest-runner/src/main/java/org/elasticsearch/test/rest/yaml/section/SetupSection.java
//   test/yaml-rest-runner/src/main/java/org/elasticsearch/test/rest/yaml/section/TeardownSection.java
//   test/yaml-rest-runner/src/main/java/org/elasticsearch/test/rest/yaml/section/ExecutableSection.java
//   test/yaml-rest-runner/src/main/java/org/elasticsearch/test/rest/yaml/section/DoSection.java (parse)
//   test/yaml-rest-runner/src/main/java/org/elasticsearch/test/rest/yaml/section/ApiCallSection.java
//   test/yaml-rest-runner/src/main/java/org/elasticsearch/test/rest/yaml/section/SetSection.java (parse)
//   test/yaml-rest-runner/src/main/java/org/elasticsearch/test/rest/yaml/section/TransformAndSetSection.java (parse)
//   test/yaml-rest-runner/src/main/java/org/elasticsearch/test/rest/yaml/section/*Assertion.java (parse)
//   test/yaml-rest-runner/src/main/java/org/elasticsearch/test/rest/yaml/section/ParserUtils.java
//   test/yaml-rest-runner/src/main/java/org/elasticsearch/test/rest/yaml/section/PrerequisiteSection.java
//   test/yaml-rest-runner/src/main/java/org/elasticsearch/test/rest/yaml/Features.java
//
// A YAML test suite: optional setup and teardown sections, then the test
// sections, each a list of executable sections. JVM artifact: the Java code
// walks a pull-parser token stream; here the parsed YAML tree is walked,
// with the same accepted shapes and error texts.

use crate::value::{parse_json_values, Value};
use crate::yaml::{parse_documents, YNode};
use std::path::Path;

pub struct Suite {
    /// "<api dir>/<file name without extension>"
    pub path: String,
    pub setup: Setup,
    pub teardown: Teardown,
    /// sorted by name (a TreeSet in ES)
    pub tests: Vec<TestSection>,
}

#[derive(Default)]
pub struct Setup {
    pub prereq: Prereq,
    pub sections: Vec<Exec>,
}

#[derive(Default)]
pub struct Teardown {
    pub prereq: Prereq,
    pub sections: Vec<Exec>,
}

pub struct TestSection {
    pub name: String,
    pub prereq: Prereq,
    pub sections: Vec<Exec>,
}

pub enum Exec {
    Do(DoSection),
    Set { line: usize, pairs: Vec<(String, String)> },
    TransformAndSet { line: usize, pairs: Vec<(String, String)> },
    Assert(Assertion),
}

impl Exec {
    pub fn line(&self) -> usize {
        match self {
            Exec::Do(d) => d.line,
            Exec::Set { line, .. } | Exec::TransformAndSet { line, .. } => *line,
            Exec::Assert(a) => a.line,
        }
    }
}

#[derive(Clone, Debug)]
pub enum AssertKind {
    Match,
    IsAfter,
    IsTrue,
    IsFalse,
    Gt,
    Gte,
    Lt,
    Lte,
    Contains,
    MatchesInAnyOrder,
    Length,
    CloseTo(f64),
    Exists,
    NotExists,
}

pub struct Assertion {
    pub line: usize,
    pub kind: AssertKind,
    pub field: String,
    pub expected: Value,
}

#[derive(Clone, Debug)]
pub enum NodeSelector {
    Attribute(String, String),
    VersionCurrent,
    VersionOriginal,
}

pub struct DoSection {
    pub line: usize,
    pub catch: Option<String>,
    pub api: String,
    pub method: Option<String>,
    /// ApiCallSection params: a repeated name joins its values with ','
    pub params: Vec<(String, String)>,
    pub bodies: Vec<Value>,
    /// case-insensitive names, first spelling kept
    pub headers: Vec<(String, String)>,
    pub node_selector: Vec<NodeSelector>,
    pub warnings: Vec<String>,
    pub warnings_regex: Vec<String>,
    pub allowed_warnings: Vec<String>,
    pub allowed_warnings_regex: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct CapabilitiesCheck {
    pub method: String,
    pub path: String,
    pub parameters: Option<String>,
    pub capabilities: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Criterion {
    True,
    False,
    HasXPack,
    ClusterFeaturesAll(Vec<String>),
    /// skip when any feature is present (on any node unless all_nodes)
    ClusterFeaturesAny(Vec<String>, bool),
    Os(Vec<String>),
    KnownIssues(Vec<(String, String)>),
    RequireCapabilities(Vec<CapabilitiesCheck>),
    SkipCapabilities(Vec<CapabilitiesCheck>),
}

/// PrerequisiteSection after build(): skip criteria (any met: skip),
/// requires criteria (all must be met) and the runner features named.
#[derive(Clone, Debug, Default)]
pub struct Prereq {
    pub skip: Vec<Criterion>,
    pub requires: Vec<Criterion>,
    pub runner_features: Vec<String>,
    pub skip_reason: Option<String>,
    pub requires_reason: Option<String>,
}

impl Prereq {
    pub fn is_empty(&self) -> bool {
        self.skip.is_empty() && self.requires.is_empty() && self.runner_features.is_empty()
    }

    pub fn build_message(&self, description: &str, is_skip: bool) -> String {
        let mut m = format!("[{description}] skipped,");
        let reason = if is_skip { &self.skip_reason } else { &self.requires_reason };
        if let Some(r) = reason.as_deref().filter(|r| !r.is_empty()) {
            m.push_str(&format!(" reason: [{r}]"));
        }
        if !self.runner_features.is_empty() {
            m.push_str(&format!(" unsupported features [{}]", self.runner_features.join(", ")));
        }
        m
    }
}

/// Features.SUPPORTED: the runner features this runner implements.
pub const SUPPORTED_FEATURES: &[&str] = &[
    "catch_unauthorized",
    "default_shards",
    "embedded_stash_key",
    "headers",
    "node_selector",
    "stash_in_key",
    "stash_in_path",
    "stash_path_replace",
    "warnings",
    "warnings_regex",
    "yaml",
    "contains",
    "matches_in_any_order",
    "transform_and_set",
    "arbitrary_key",
    "allowed_warnings",
    "allowed_warnings_regex",
    "close_to",
    "is_after",
    "capabilities",
];

type R<T> = Result<T, String>;

fn at(node: &YNode, msg: impl std::fmt::Display) -> String {
    format!("line {}: {msg}", node.line())
}

/// Parse one test file. `root` is the directory holding the API dirs.
pub fn parse_suite(root: &Path, file: &Path) -> R<Suite> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let rel = file.strip_prefix(root).unwrap_or(file);
    let api = rel.parent().map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
    let stem = file.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let path = if api.is_empty() { stem } else { format!("{api}/{stem}") };
    let docs = parse_documents(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    // the documents' top-level entries in order: setup, teardown, tests
    let mut entries: Vec<(&YNode, &YNode)> = Vec::new();
    for d in &docs {
        match d {
            YNode::Map { entries: es, .. } => entries.extend(es.iter().map(|(k, v)| (k, v))),
            YNode::Scalar { text, .. } if text.is_empty() => {}
            other => return Err(at(other, "expected token to be START_OBJECT")),
        }
    }
    let mut i = 0;
    let mut suite = Suite { path, setup: Setup::default(), teardown: Teardown::default(), tests: Vec::new() };
    if let Some((k, v)) = entries.get(i) {
        if k.text() == Some("setup") {
            let (prereq, items) = prereq_and_items(v)?;
            for (name, body) in items {
                match name.as_str() {
                    "do" => suite.setup.sections.push(Exec::Do(parse_do(body)?)),
                    "set" => suite.setup.sections.push(parse_set(body, false)?),
                    other => return Err(at(body, format!("section [{other}] not supported within setup section"))),
                }
            }
            suite.setup.prereq = prereq;
            i += 1;
        }
    }
    if let Some((k, v)) = entries.get(i) {
        if k.text() == Some("teardown") {
            let (prereq, items) = prereq_and_items(v)?;
            for (name, body) in items {
                if name != "do" {
                    return Err(at(body, format!("section [{name}] not supported within teardown section")));
                }
                suite.teardown.sections.push(Exec::Do(parse_do(body)?));
            }
            suite.teardown.prereq = prereq;
            i += 1;
        }
    }
    for (k, v) in &entries[i..] {
        let name = k.key_text();
        let parsed = (|| -> R<TestSection> {
            let (prereq, items) = prereq_and_items(v)?;
            let mut sections = Vec::new();
            for (sname, body) in items {
                sections.push(parse_executable(&sname, body).map_err(|e| format!("Error parsing section starting at [{}]: {e}", body.line()))?);
            }
            Ok(TestSection { name: name.clone(), prereq, sections })
        })()
        .map_err(|e| format!("Error parsing test named [{name}]: {e}"))?;
        if suite.tests.iter().any(|t| t.name == parsed.name) {
            return Err(format!("line {}: duplicate test section [{}]", k.line(), parsed.name));
        }
        suite.tests.push(parsed);
    }
    // String.compareTo order: UTF-16 code units
    suite.tests.sort_by(|a, b| a.name.encode_utf16().cmp(b.name.encode_utf16()));
    Ok(suite)
}

/// The list of single-entry maps a section holds, with the leading skip /
/// requires entries parsed into the prerequisite.
fn prereq_and_items(v: &YNode) -> R<(Prereq, Vec<(String, &YNode)>)> {
    let items: Vec<(String, &YNode)> = match v {
        YNode::Seq { items, .. } => {
            let mut out = Vec::new();
            for it in items {
                match it {
                    YNode::Map { entries, .. } => out.extend(entries.iter().map(|(k, v)| (k.key_text(), v))),
                    other => return Err(at(other, "malformed test section: field name expected")),
                }
            }
            out
        }
        YNode::Scalar { text, .. } if text.is_empty() => Vec::new(),
        other => return Err(at(other, "malformed test section: field name expected but found a value")),
    };
    let mut b = PrereqBuilder::default();
    let mut has = false;
    let mut n = 0;
    while n < items.len() && (items[n].0 == "skip" || items[n].0 == "requires") {
        if items[n].0 == "skip" {
            parse_skip(items[n].1, &mut b)?;
        } else {
            parse_requires(items[n].1, &mut b)?;
        }
        has = true;
        n += 1;
    }
    if has {
        let where_ = items.get(n).map(|(_, v)| *v).unwrap_or(v);
        b.validate().map_err(|e| at(where_, e))?;
    }
    Ok((b.build(), items[n..].to_vec()))
}

#[derive(Default)]
struct PrereqBuilder {
    skip_reason: Option<String>,
    skip_all_nodes: bool,
    skip_os: Vec<String>,
    skip_known_issues: Vec<(String, String)>,
    skip_awaits_fix: Option<String>,
    skip_cluster_features: Vec<String>,
    skip_capabilities: Vec<CapabilitiesCheck>,
    requires_reason: Option<String>,
    runner_features: Vec<String>,
    required_cluster_features: Vec<String>,
    required_capabilities: Vec<CapabilitiesCheck>,
    /// None = not specified, Some(true) = xpack, Some(false) = no_xpack
    xpack: Option<bool>,
    xpack_mismatched: bool,
}

impl PrereqBuilder {
    fn feature(&mut self, f: &str) {
        match f {
            "xpack" => {
                if self.xpack == Some(false) {
                    self.xpack_mismatched = true;
                } else {
                    self.xpack = Some(true);
                }
            }
            "no_xpack" => {
                if self.xpack == Some(true) {
                    self.xpack_mismatched = true;
                } else {
                    self.xpack = Some(false);
                }
            }
            other => self.runner_features.push(other.to_string()),
        }
    }

    fn validate(&self) -> R<()> {
        let empty = |s: &Option<String>| s.as_deref().is_none_or(str::is_empty);
        let any_skip_predicate = !self.skip_os.is_empty()
            || !self.skip_cluster_features.is_empty()
            || !self.skip_capabilities.is_empty()
            || !self.skip_known_issues.is_empty();
        if !any_skip_predicate
            && empty(&self.skip_awaits_fix)
            && self.xpack.is_none()
            && !self.xpack_mismatched
            && self.runner_features.is_empty()
            && self.required_capabilities.is_empty()
            && self.required_cluster_features.is_empty()
        {
            return Err("at least one predicate is mandatory within a skip or requires section".into());
        }
        if empty(&self.skip_reason) && any_skip_predicate {
            return Err("reason is mandatory within this skip section".into());
        }
        if empty(&self.requires_reason) && !(self.required_cluster_features.is_empty() && self.required_capabilities.is_empty()) {
            return Err("reason is mandatory within this requires section".into());
        }
        if !self.skip_os.is_empty() && !self.runner_features.iter().any(|f| f == "skip_os") {
            return Err("if os is specified, test runner feature [skip_os] must be set".into());
        }
        if self.xpack_mismatched {
            return Err("either [xpack] or [no_xpack] can be present, not both".into());
        }
        if self.skip_cluster_features.iter().any(|f| self.required_cluster_features.contains(f)) {
            return Err("a cluster feature can be specified either in [requires] or [skip], not both".into());
        }
        Ok(())
    }

    fn build(self) -> Prereq {
        let base = |skip, requires| Prereq {
            skip,
            requires,
            runner_features: self.runner_features.clone(),
            skip_reason: self.skip_reason.clone(),
            requires_reason: self.requires_reason.clone(),
        };
        if !self.runner_features.iter().all(|f| SUPPORTED_FEATURES.contains(&f.as_str())) {
            return base(Vec::new(), vec![Criterion::False]);
        }
        if self.skip_awaits_fix.as_deref().is_some_and(|s| !s.is_empty()) {
            return base(vec![Criterion::True], Vec::new());
        }
        let mut skip = Vec::new();
        let mut requires = Vec::new();
        if self.xpack == Some(true) {
            requires.push(Criterion::HasXPack);
        }
        if !self.required_cluster_features.is_empty() {
            requires.push(Criterion::ClusterFeaturesAll(self.required_cluster_features.clone()));
        }
        if !self.required_capabilities.is_empty() {
            requires.push(Criterion::RequireCapabilities(self.required_capabilities.clone()));
        }
        if self.xpack == Some(false) {
            skip.push(Criterion::HasXPack);
        }
        if !self.skip_os.is_empty() {
            skip.push(Criterion::Os(self.skip_os.clone()));
        }
        if !self.skip_cluster_features.is_empty() {
            skip.push(Criterion::ClusterFeaturesAny(self.skip_cluster_features.clone(), self.skip_all_nodes));
        }
        if !self.skip_capabilities.is_empty() {
            skip.push(Criterion::SkipCapabilities(self.skip_capabilities.clone()));
        }
        if !self.skip_known_issues.is_empty() {
            skip.push(Criterion::KnownIssues(self.skip_known_issues.clone()));
        }
        base(skip, requires)
    }
}

fn map_entries<'a>(section: &str, v: &'a YNode) -> R<&'a [(YNode, YNode)]> {
    match v {
        YNode::Map { entries, .. } => Ok(entries),
        _ => Err(format!("Expected [START_OBJECT], found [{}], the {section} section is not properly indented", token_name(v))),
    }
}

fn token_name(v: &YNode) -> &'static str {
    match v {
        YNode::Map { .. } => "START_OBJECT",
        YNode::Seq { .. } => "START_ARRAY",
        YNode::Scalar { .. } => "VALUE_STRING",
    }
}

fn strings(v: &YNode) -> Vec<String> {
    match v {
        YNode::Seq { items, .. } => items.iter().filter_map(|i| i.text().map(str::to_string)).collect(),
        YNode::Scalar { text, .. } => vec![text.clone()],
        _ => Vec::new(),
    }
}

fn unexpected(section: &str, name: &str, v: &YNode) -> String {
    at(v, format!("field [{name}] of type [{}] not supported within {section} section", token_name(v)))
}

fn parse_skip(v: &YNode, b: &mut PrereqBuilder) -> R<()> {
    for (k, val) in map_entries("skip", v)? {
        let name = k.key_text();
        match (name.as_str(), val) {
            ("reason", YNode::Scalar { text, .. }) => b.skip_reason = Some(text.clone()),
            ("features", YNode::Scalar { .. } | YNode::Seq { .. }) => strings(val).iter().for_each(|f| b.feature(f)),
            ("os", YNode::Scalar { .. } | YNode::Seq { .. }) => b.skip_os.extend(strings(val)),
            ("cluster_features", YNode::Scalar { .. } | YNode::Seq { .. }) => b.skip_cluster_features.extend(strings(val)),
            ("awaits_fix", YNode::Scalar { text, .. }) => b.skip_awaits_fix = Some(text.clone()),
            ("all_nodes", s @ YNode::Scalar { .. }) => b.skip_all_nodes = matches!(s.to_value(), Value::Bool(true)),
            ("known_issues", YNode::Seq { items, .. }) => {
                for it in items {
                    let m = it.to_value();
                    let keys: Vec<&str> = match &m {
                        Value::Map(e) => e.iter().map(|(k, _)| k.as_str()).collect(),
                        _ => Vec::new(),
                    };
                    let mut sorted = keys.clone();
                    sorted.sort();
                    if sorted != ["cluster_feature", "fixed_by"] {
                        return Err(at(it, format!("Expected all of [cluster_feature, fixed_by], but got [{}]", keys.join(", "))));
                    }
                    let s = |k: &str| m.get(k).map(Value::java_string).unwrap_or_default();
                    b.skip_known_issues.push((s("cluster_feature"), s("fixed_by")));
                }
            }
            ("capabilities", YNode::Seq { items, .. }) => {
                for it in items {
                    b.skip_capabilities.push(parse_capabilities(it)?);
                }
            }
            _ => return Err(unexpected("skip", &name, val)),
        }
    }
    Ok(())
}

fn parse_requires(v: &YNode, b: &mut PrereqBuilder) -> R<()> {
    for (k, val) in map_entries("requires", v)? {
        let name = k.key_text();
        match (name.as_str(), val) {
            ("reason", YNode::Scalar { text, .. }) => b.requires_reason = Some(text.clone()),
            ("test_runner_features", YNode::Scalar { .. } | YNode::Seq { .. }) => strings(val).iter().for_each(|f| b.feature(f)),
            ("cluster_features", YNode::Scalar { .. } | YNode::Seq { .. }) => b.required_cluster_features.extend(strings(val)),
            ("capabilities", YNode::Seq { items, .. }) => {
                for it in items {
                    b.required_capabilities.push(parse_capabilities(it)?);
                }
            }
            _ => return Err(unexpected("requires", &name, val)),
        }
    }
    Ok(())
}

fn parse_capabilities(it: &YNode) -> R<CapabilitiesCheck> {
    let m = it.to_value();
    let Value::Map(entries) = &m else { return Err(at(it, "Expected some of [method, path, parameters, capabilities]")) };
    for (k, _) in entries {
        if !["method", "path", "parameters", "capabilities"].contains(&k.as_str()) {
            let keys: Vec<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
            return Err(at(it, format!("Expected some of [method, path, parameters, capabilities], but got [{}]", keys.join(", "))));
        }
    }
    let ensure = |v: &Value| match v {
        Value::Str(s) => Ok(s.clone()),
        other => Err(format!("Expected STRING, but got: {}", other.java_string())),
    };
    let list = |name: &str| -> R<Option<String>> {
        match m.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::List(l)) => Ok(Some(l.iter().map(ensure).collect::<R<Vec<_>>>()?.join(","))),
            Some(v) => ensure(v).map(Some),
        }
    };
    let path = m.get("path").ok_or_else(|| at(it, "path is required"))?;
    Ok(CapabilitiesCheck {
        method: ensure(m.get("method").unwrap_or(&Value::Str("GET".into())))?,
        path: ensure(path)?,
        parameters: list("parameters")?,
        capabilities: list("capabilities")?,
    })
}

fn parse_executable(name: &str, body: &YNode) -> R<Exec> {
    let line = body.line();
    let assertion = |kind: AssertKind, field: String, expected: Value| Ok(Exec::Assert(Assertion { line, kind, field, expected }));
    match name {
        "do" => Ok(Exec::Do(parse_do(body)?)),
        "set" => parse_set(body, false),
        "transform_and_set" => parse_set(body, true),
        "is_true" => assertion(AssertKind::IsTrue, field_text(body)?, Value::Bool(true)),
        "is_false" => assertion(AssertKind::IsFalse, field_text(body)?, Value::Bool(false)),
        "exists" => assertion(AssertKind::Exists, field_text(body)?, Value::Bool(true)),
        "not_exists" => assertion(AssertKind::NotExists, field_text(body)?, Value::Bool(false)),
        "match" | "is_after" | "contains" | "matches_in_any_order" => {
            let (f, v) = tuple(body)?;
            let kind = match name {
                "match" => AssertKind::Match,
                "is_after" => AssertKind::IsAfter,
                "contains" => AssertKind::Contains,
                _ => AssertKind::MatchesInAnyOrder,
            };
            assertion(kind, f, v)
        }
        "gt" | "gte" | "lt" | "lte" => {
            let (f, v) = tuple(body)?;
            if !v.is_comparable() {
                let simple = v.class_name().rsplit('.').next().unwrap_or("Object").to_string();
                return Err(format!("{name} section can only be used with objects that support natural ordering, found {simple}"));
            }
            let kind = match name {
                "gt" => AssertKind::Gt,
                "gte" => AssertKind::Gte,
                "lt" => AssertKind::Lt,
                _ => AssertKind::Lte,
            };
            assertion(kind, f, v)
        }
        "length" => {
            let (f, v) = tuple(body)?;
            let n = match &v {
                n if n.is_number() => n.int_value().unwrap_or_default(),
                other => other.java_string().parse::<i32>().map_err(|_| "length is not a valid number".to_string())?,
            };
            assertion(AssertKind::Length, f, Value::Int(n))
        }
        "close_to" => {
            let (f, v) = tuple(body)?;
            let Value::Map(m) = &v else {
                return Err(format!("expected a map with value and error but got {}", v.class_name().rsplit('.').next().unwrap_or("")));
            };
            if m.len() != 2 {
                return Err(format!("expected a map with value and error but got a map with {} fields", m.len()));
            }
            let value = v.get("value").filter(|x| !matches!(x, Value::Null)).ok_or("value is missing")?.clone();
            let err = v.get("error").and_then(Value::double_value).ok_or("error is missing or not a number")?;
            assertion(AssertKind::CloseTo(err), f, value)
        }
        other => Err(format!("unknown section [{other}]")),
    }
}

/// ParserUtils.parseField
fn field_text(body: &YNode) -> R<String> {
    match body {
        YNode::Scalar { text, .. } => Ok(text.clone()),
        other => Err(at(other, "expected a field name value")),
    }
}

/// ParserUtils.parseTuple: a single-entry object.
fn tuple(body: &YNode) -> R<(String, Value)> {
    match body {
        YNode::Map { entries, .. } if entries.len() == 1 => Ok((entries[0].0.key_text(), entries[0].1.to_value())),
        YNode::Map { entries, .. } => Err(format!("expected key value pair but found an object with {} fields", entries.len())),
        other => Err(at(other, format!("malformed test section: field name expected but found {}", token_name(other)))),
    }
}

fn parse_set(body: &YNode, transform: bool) -> R<Exec> {
    let line = body.line();
    let mut pairs = Vec::new();
    if let YNode::Map { entries, .. } = body {
        for (k, v) in entries {
            if let YNode::Scalar { text, .. } = v {
                pairs.push((k.key_text(), text.clone()));
            }
        }
    }
    if pairs.is_empty() {
        let which = if transform { "transform_and_set" } else { "set" };
        return Err(format!("line {line}: {which} section must set at least a value"));
    }
    Ok(if transform { Exec::TransformAndSet { line, pairs } } else { Exec::Set { line, pairs } })
}

fn parse_do(body: &YNode) -> R<DoSection> {
    let YNode::Map { entries, line } = body else {
        return Err(format!("expected [START_OBJECT], found [{}], the do section is not properly indented", token_name(body)));
    };
    let mut d = DoSection {
        line: *line,
        catch: None,
        api: String::new(),
        method: None,
        params: Vec::new(),
        bodies: Vec::new(),
        headers: Vec::new(),
        node_selector: Vec::new(),
        warnings: Vec::new(),
        warnings_regex: Vec::new(),
        allowed_warnings: Vec::new(),
        allowed_warnings_regex: Vec::new(),
    };
    let mut have_api = false;
    for (k, v) in entries {
        let name = k.key_text();
        match v {
            // VALUE_NULL is not a value token (Token.isValue): no branch
            // of DoSection.parse takes it, so the field is passed over
            YNode::Scalar { .. } if matches!(v.to_value(), Value::Null) => {}
            YNode::Scalar { text, .. } => {
                if name == "catch" {
                    d.catch = Some(text.clone());
                } else {
                    return Err(at(v, format!("unsupported field [{name}]")));
                }
            }
            YNode::Seq { items, .. } => {
                let list = match name.as_str() {
                    "warnings" => &mut d.warnings,
                    "warnings_regex" => &mut d.warnings_regex,
                    "allowed_warnings" => &mut d.allowed_warnings,
                    "allowed_warnings_regex" => &mut d.allowed_warnings_regex,
                    _ => return Err(at(v, format!("unknown array [{name}]"))),
                };
                for it in items {
                    match it.text() {
                        Some(t) => list.push(t.to_string()),
                        None => return Err(at(it, format!("[{name}] must be a string array but saw [{}]", token_name(it)))),
                    }
                }
            }
            YNode::Map { entries: inner, .. } => match name.as_str() {
                "headers" => {
                    for (hk, hv) in inner {
                        if let Some(t) = hv.text() {
                            let hn = hk.key_text();
                            match d.headers.iter_mut().find(|(n, _)| n.eq_ignore_ascii_case(&hn)) {
                                Some(e) => e.1 = t.to_string(),
                                None => d.headers.push((hn, t.to_string())),
                            }
                        }
                    }
                }
                "node_selector" => {
                    for (sk, sv) in inner {
                        match sk.key_text().as_str() {
                            "attribute" => match sv {
                                YNode::Map { entries: attrs, .. } => {
                                    for (ak, av) in attrs {
                                        let t = av.text().ok_or_else(|| at(av, format!("expected [{}] to be a value", ak.key_text())))?;
                                        d.node_selector.push(NodeSelector::Attribute(ak.key_text(), t.to_string()));
                                    }
                                }
                                _ => return Err(at(sv, "expected START_OBJECT")),
                            },
                            "version" => match sv.text() {
                                Some("current") => d.node_selector.push(NodeSelector::VersionCurrent),
                                Some("original") => d.node_selector.push(NodeSelector::VersionOriginal),
                                Some(other) => {
                                    return Err(at(
                                        sv,
                                        format!("unknown version selector [{other}]. Only [current] and [original] are allowed."),
                                    ))
                                }
                                None => return Err(at(sv, "expected [version] to be a value")),
                            },
                            other => return Err(at(sv, format!("unknown node_selector [{other}]"))),
                        }
                    }
                }
                _ => {
                    // the API call; a later one replaces an earlier one
                    have_api = true;
                    d.api = name.clone();
                    d.params.clear();
                    d.bodies.clear();
                    d.method = None;
                    for (pk, pv) in inner {
                        api_param(&mut d, &pk.key_text(), pv)?;
                    }
                }
            },
        }
    }
    if !have_api {
        return Err("client call section is mandatory within a do section".into());
    }
    for w in &d.warnings {
        if d.allowed_warnings.contains(w) {
            return Err(format!("the warning [{w}] was both allowed and expected"));
        }
    }
    for p in &d.warnings_regex {
        if d.allowed_warnings_regex.contains(p) {
            return Err(format!("the warning pattern [{p}] was both allowed and expected"));
        }
    }
    Ok(d)
}

/// One parameter of the API call, following the token-level reading of
/// DoSection.parse: scalars are text, a body string is parsed as one or more
/// JSON objects, a body object or a list of objects/strings adds bodies, a
/// list of scalars joins with ','.
fn api_param(d: &mut DoSection, name: &str, v: &YNode) -> R<()> {
    match v {
        YNode::Scalar { text, .. } => scalar_param(d, name, text, v),
        YNode::Map { .. } => {
            if name == "body" {
                d.bodies.push(v.to_value());
            }
            Ok(())
        }
        YNode::Seq { items, .. } => {
            for it in items {
                match it {
                    YNode::Scalar { text, .. } => scalar_param(d, name, text, it)?,
                    YNode::Map { .. } if name == "body" => d.bodies.push(it.to_value()),
                    _ => {}
                }
            }
            Ok(())
        }
    }
}

fn scalar_param(d: &mut DoSection, name: &str, text: &str, node: &YNode) -> R<()> {
    match name {
        "body" => {
            for b in parse_json_values(text).map_err(|e| at(node, format!("body is not valid JSON: {e}")))? {
                match b {
                    Value::Map(_) => d.bodies.push(b),
                    other => return Err(at(node, format!("body must hold JSON objects, got {}", other.java_string()))),
                }
            }
        }
        "method" => d.method = Some(text.to_string()),
        _ => match d.params.iter_mut().find(|(k, _)| k == name) {
            Some(e) => e.1 = format!("{},{text}", e.1),
            None => d.params.push((name.to_string(), text.to_string())),
        },
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_null_field_of_a_do_section_is_passed_over() {
        let docs = parse_documents("do:\n  warnings:\n  search:\n    index: test\n").unwrap();
        let YNode::Map { entries, .. } = &docs[0] else { panic!("a map") };
        let d = parse_do(&entries[0].1).unwrap();
        assert_eq!(d.api, "search");
        assert!(d.warnings.is_empty());
        let docs = parse_documents("do:\n  warnings: x\n  search: {}\n").unwrap();
        let YNode::Map { entries, .. } = &docs[0] else { panic!("a map") };
        let Err(e) = parse_do(&entries[0].1) else { panic!("an error") };
        assert!(e.contains("unsupported field [warnings]"), "{e}");
    }
}
