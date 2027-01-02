// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   test/framework/src/main/java/org/elasticsearch/test/rest/Stash.java
//   test/framework/src/main/java/org/elasticsearch/test/rest/ObjectPath.java
//   test/framework/src/main/java/org/elasticsearch/test/rest/ESRestTestFeatureService.java (clusterHasFeature)
//   test/yaml-rest-runner/src/main/java/org/elasticsearch/test/rest/yaml/ClientYamlTestExecutionContext.java
//   test/yaml-rest-runner/src/main/java/org/elasticsearch/test/rest/yaml/ClientYamlTestClient.java
//   test/yaml-rest-runner/src/main/java/org/elasticsearch/test/rest/yaml/ClientYamlTestResponse.java
//   test/yaml-rest-runner/src/main/java/org/elasticsearch/test/rest/yaml/section/DoSection.java (execute)
//   test/yaml-rest-runner/src/main/java/org/elasticsearch/test/rest/yaml/section/Assertion.java and the
//     *Assertion.java, SetSection.java, TransformAndSetSection.java doAssert/execute methods
//   test/yaml-rest-runner/src/main/java/org/elasticsearch/test/rest/yaml/section/PrerequisiteSection.java (evaluate)
//   test/yaml-rest-runner/src/main/java/org/elasticsearch/test/rest/yaml/section/Prerequisites.java
//   server/src/main/java/org/elasticsearch/common/logging/HeaderWarning.java (warning header parsing and encoding)
//   server/src/main/java/org/elasticsearch/rest/action/admin/indices/RestPutIndexTemplateAction.java (DEPRECATION_WARNING)
//
// Executing test sections against a node. JVM artifacts not carried over:
// the low-level REST client's connection pool and node sniffing (one node,
// one connection per request), JUnit's assumption and error-collector
// machinery (a section error is recorded and the test goes on, as the
// collector does), random content types for request bodies (always JSON
// here, see TESTING.md section 3).

use crate::http::{self, encode_path_part, form_encode, Response};
use crate::spec::{Body, RestSpec};
use crate::suite::{AssertKind, Assertion, CapabilitiesCheck, Criterion, DoSection, Exec, NodeSelector, Prereq};
use crate::value::{java_hashmap_order, parse_json, write_json, Value};
use crate::yaml::parse_yaml_value;
use regex::Regex;
use std::collections::HashSet;

/// The version the runner is built for: Build.current().version().
pub const CURRENT_VERSION: &str = "9.6.0";

/// A tiny deterministic PRNG for the runner's randomized choices (path,
/// method, body as `source`), seeded per test like RandomizedTest.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    fn next(&mut self) -> u64 {
        // splitmix64
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    /// RandomizedTest.frequently(): true 90% of the time
    pub fn frequently(&mut self) -> bool {
        self.below(10) != 0
    }
}

pub type Fail = String;

// ---------------------------------------------------------------- stash

#[derive(Default)]
pub struct Stash {
    map: Vec<(String, Value)>,
}

fn extended_key() -> &'static Regex {
    static R: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    R.get_or_init(|| Regex::new(r"(\\)?\$\{([^}]+)\}").expect("regex"))
}

impl Stash {
    pub fn stash_value(&mut self, key: &str, value: Value) {
        match self.map.iter_mut().find(|(k, _)| k == key) {
            Some(e) => e.1 = value,
            None => self.map.push((key.to_string(), value)),
        }
    }

    pub fn clear(&mut self) {
        self.map.clear();
    }

    pub fn contains_stashed_value(&self, key: &Value) -> bool {
        match key {
            Value::Str(s) => s.starts_with('$') || extended_key().is_match(s),
            _ => false,
        }
    }

    fn contains_str(&self, s: &str) -> bool {
        s.starts_with('$') || extended_key().is_match(s)
    }

    pub fn is_stashed_value(&self, s: &str) -> bool {
        if s.starts_with('$') {
            return true;
        }
        extended_key().find(s).is_some_and(|m| m.start() == 0 && m.end() == s.len())
    }

    pub fn get_value(&self, key: &str) -> Result<Value, Fail> {
        let bytes = key.as_bytes();
        if bytes.first() == Some(&b'$') {
            if bytes.len() < 2 {
                return Err(format!("String index out of range: 1 (stash key [{key}])"));
            }
            if bytes[1] != b'{' {
                return self.unstash(&key[1..]);
            }
        }
        let mut out = String::new();
        let mut last = 0;
        let mut found = false;
        for caps in extended_key().captures_iter(key) {
            found = true;
            let m = caps.get(0).expect("group 0");
            out.push_str(&key[last..m.start()]);
            if caps.get(1).is_none() {
                out.push_str(&self.unstash(&caps[2])?.java_string());
            } else {
                out.push_str(&m.as_str()[1..]);
            }
            last = m.end();
        }
        if !found {
            return Err(format!("Doesn't contain any stash keys [{key}]"));
        }
        out.push_str(&key[last..]);
        Ok(Value::Str(out))
    }

    fn unstash(&self, key: &str) -> Result<Value, Fail> {
        let root = Value::Map(self.map.clone());
        match evaluate_path(&root, key, self)? {
            Some(v) if !matches!(v, Value::Null) => Ok(v),
            _ => Err(format!("stashed value not found for key [{key}]")),
        }
    }

    /// replaceStashedValues: maps come back as HashMaps.
    pub fn replace_stashed_values(&self, v: &Value) -> Result<Value, Fail> {
        self.unstash_object(&mut Vec::new(), v)
    }

    fn unstash_object(&self, path: &mut Vec<String>, obj: &Value) -> Result<Value, Fail> {
        match obj {
            Value::List(items) => {
                let mut out = Vec::new();
                for (i, o) in items.iter().enumerate() {
                    path.push(i.to_string());
                    let r = if self.contains_stashed_value(o) {
                        self.get_value_with_path(path, o.as_str().unwrap_or_default())?
                    } else {
                        self.unstash_object(path, o)?
                    };
                    out.push(r);
                    path.pop();
                }
                Ok(Value::List(out))
            }
            Value::Map(entries) => {
                let mut result: Vec<(String, Value)> = Vec::new();
                for (k, v) in entries {
                    let key = if self.contains_str(k) { self.get_value(k)?.java_string() } else { k.clone() };
                    path.push(key.clone());
                    let value = if self.contains_stashed_value(v) {
                        self.get_value_with_path(path, v.as_str().unwrap_or_default())?
                    } else {
                        self.unstash_object(path, v)?
                    };
                    path.pop();
                    if result.iter().any(|(k2, _)| *k2 == key) {
                        return Err(format!(
                            "Unstashing has caused a key conflict! The map is [{}] and the key is [{k}] which unstashes to [{key}]",
                            Value::Map(result).java_string()
                        ));
                    }
                    result.push((key, value));
                }
                Ok(Value::Map(java_hashmap_order(result)))
            }
            other => Ok(other.clone()),
        }
    }

    fn get_value_with_path(&self, path: &[String], key: &str) -> Result<Value, Fail> {
        if !key.contains("$_path") {
            return self.get_value(key);
        }
        let built = path.iter().map(|p| p.replace('.', "\\.")).collect::<Vec<_>>().join(".");
        self.get_value(&key.replace("$_path", &built))
    }

}

/// ObjectPath.parsePath: '.' separates, a backslash makes the next '.'
/// literal (the escape stays armed until a '.' is seen, as in ES).
fn parse_path(path: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut escape = false;
    for c in path.chars() {
        if c == '\\' {
            escape = true;
            continue;
        }
        if c == '.' {
            if escape {
                escape = false;
            } else {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                continue;
            }
        }
        cur.push(c);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// ObjectPath.evaluate(path, stash)
pub fn evaluate_path(root: &Value, path: &str, stash: &Stash) -> Result<Option<Value>, Fail> {
    let mut cur = root.clone();
    for part in parse_path(path) {
        let key = if stash.contains_str(&part) { stash.get_value(&part)?.java_string() } else { part };
        let next = match &cur {
            Value::Map(m) => {
                if key == "_arbitrary_key_" {
                    if m.is_empty() {
                        return Err(format!("requested [{key}] but the map was empty"));
                    }
                    if m.iter().any(|(k, _)| *k == key) {
                        return Err(format!("requested meta-key [{key}] but the map unexpectedly contains this key"));
                    }
                    Some(Value::Str(m[0].0.clone()))
                } else {
                    m.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone())
                }
            }
            Value::List(l) => {
                let idx: i64 = key.parse().map_err(|_| format!("element was a list, but [{key}] was not numeric"))?;
                if idx < 0 || idx as usize >= l.len() {
                    return Err(format!("element was a list with {} elements, but [{key}] was out of bounds", l.len()));
                }
                Some(l[idx as usize].clone())
            }
            other => return Err(format!("no object found for [{key}] within object of class [{}]", other.class_name())),
        };
        match next {
            None | Some(Value::Null) => return Ok(None),
            Some(v) => cur = v,
        }
    }
    Ok(Some(cur))
}

// ------------------------------------------------------------- responses

#[derive(Clone, Copy, PartialEq)]
enum XType {
    Json,
    Yaml,
    Binary,
}

/// XContentType.fromMediaType, for the formats that matter here.
fn xcontent_type(media: &str) -> Option<XType> {
    let base = media.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    match base.as_str() {
        "application/json" | "application/x-ndjson" | "application/*" => Some(XType::Json),
        "application/yaml" => Some(XType::Yaml),
        "application/cbor" | "application/smile" => Some(XType::Binary),
        b if b.starts_with("application/vnd.elasticsearch+") => match b.rsplit('+').next() {
            Some("json") | Some("x-ndjson") => Some(XType::Json),
            Some("yaml") => Some(XType::Yaml),
            Some(_) => Some(XType::Binary),
            None => None,
        },
        _ => None,
    }
}

pub struct TestResponse {
    pub raw: Response,
    pub parsed: Option<Value>,
}

impl TestResponse {
    fn new(raw: Response) -> Result<TestResponse, Fail> {
        let ct = raw.header("Content-Type").map(str::to_string);
        let xt = ct.as_deref().and_then(xcontent_type);
        let parsed = match (&raw.body, xt) {
            (Some(b), Some(t)) => {
                if b.is_empty() {
                    return Err(format!("Empty body is invalid for content-type [{}]", ct.unwrap_or_default()));
                }
                let text = String::from_utf8_lossy(b);
                Some(match t {
                    XType::Json => parse_json(&text).map_err(|e| format!("unable to parse response body: {e}"))?,
                    XType::Yaml => parse_yaml_value(&text).map_err(|e| format!("unable to parse response body: {e}"))?,
                    XType::Binary => return Err("runner: binary response bodies (cbor, smile) are not supported".into()),
                })
            }
            _ => None,
        };
        Ok(TestResponse { raw, parsed })
    }

    pub fn status(&self) -> u16 {
        self.raw.status
    }

    pub fn body_string(&self) -> String {
        self.raw.body.as_deref().map(|b| String::from_utf8_lossy(b).to_string()).unwrap_or_else(|| "null".into())
    }

    pub fn body_value(&self) -> Value {
        match (&self.parsed, &self.raw.body) {
            (Some(v), _) => v.clone(),
            (None, Some(b)) => Value::Str(String::from_utf8_lossy(b).to_string()),
            (None, None) => Value::Null,
        }
    }

    fn evaluate(&self, path: &str, stash: &Stash) -> Result<Option<Value>, Fail> {
        match &self.parsed {
            None => {
                if path.is_empty() && self.raw.method == "HEAD" {
                    return Ok(Some(Value::Bool(self.raw.status < 400)));
                }
                Ok(None)
            }
            Some(v) => evaluate_path(v, path, stash),
        }
    }
}

// --------------------------------------------------------------- cluster

/// What the prerequisites are evaluated against: the nodes' versions and
/// features, whether x-pack is present, and the node answering capability
/// checks (the reference node when one is given, else the target).
pub struct ClusterInfo {
    pub versions: Vec<String>,
    pub node_features: Vec<HashSet<String>>,
    pub has_xpack: bool,
    pub os: String,
    pub capabilities_host: String,
}

fn parse_semver(s: &str) -> Option<(u32, u32, u32)> {
    let core = s.split('-').next()?;
    let mut it = core.split('.').map(|p| p.parse::<u32>().ok());
    Some((it.next()??, it.next()??, it.next()??))
}

impl ClusterInfo {
    /// ESRestTestFeatureService.clusterHasFeature without feature metadata.
    pub fn has_feature(&self, feature: &str, any: bool) -> Result<bool, Fail> {
        let present = if any {
            self.node_features.iter().any(|s| s.contains(feature))
        } else {
            !self.node_features.is_empty() && self.node_features.iter().all(|s| s.contains(feature))
        };
        if present {
            return Ok(true);
        }
        if let Some(v) = feature.strip_prefix("gte_v") {
            if let Some(ver) = parse_semver(v).filter(|_| v.split('.').count() == 3) {
                let current = parse_semver(CURRENT_VERSION).expect("version");
                if ver > current {
                    return Err(format!(
                        "Cannot use a synthetic feature [{feature}] for a version after the current version [{CURRENT_VERSION}]"
                    ));
                }
                if ver == current {
                    return Err(format!(
                        "Cannot use a synthetic feature [{feature}] for the current version [{CURRENT_VERSION}]; please define a test cluster feature alongside the corresponding code change instead"
                    ));
                }
                let nodes: Vec<_> = self.versions.iter().filter_map(|n| parse_semver(n)).collect();
                if nodes.is_empty() {
                    return Ok(true);
                }
                return Ok(if any { nodes.iter().any(|n| *n >= ver) } else { nodes.iter().all(|n| *n >= ver) });
            }
        }
        Ok(false)
    }
}

// --------------------------------------------------------------- context

pub struct Context<'a> {
    pub spec: &'a RestSpec,
    pub host: String,
    pub stash: Stash,
    pub response: Option<TestResponse>,
    pub rng: Rng,
    pub node_version: String,
    /// DIVERGENCES D-0003: the X-elastic-product response header check is
    /// relaxed (and counted) instead of failing the section
    pub relax_product_header: bool,
    pub product_header_relaxed: usize,
}

pub enum CallError {
    /// a ResponseException: an error status the request did not ignore
    Response(TestResponse),
    Other(Fail),
}

impl<'a> Context<'a> {
    pub fn clear(&mut self) {
        self.response = None;
        self.stash.clear();
    }

    pub fn response_value(&self, path: &str) -> Result<Option<Value>, Fail> {
        match &self.response {
            Some(r) => r.evaluate(path, &self.stash),
            None => Err("no response to evaluate (NullPointerException)".into()),
        }
    }

    /// ClientYamlTestExecutionContext.callApi
    pub fn call_api(
        &mut self,
        api: &str,
        method: Option<&str>,
        params: &[(String, String)],
        bodies: &[Value],
        headers: &[(String, String)],
        selector: &[NodeSelector],
    ) -> Result<(), CallError> {
        let mut req_params: Vec<(String, String)> = params.to_vec();
        match req_params.iter().position(|(k, _)| k == "error_trace") {
            None => req_params.push(("error_trace".into(), "true".into())),
            Some(i) if req_params[i].1 == "false" => {
                req_params.remove(i);
            }
            Some(_) => {}
        }
        for p in req_params.iter_mut() {
            if self.stash.contains_str(&p.1) {
                p.1 = self.stash.get_value(&p.1).map_err(CallError::Other)?.java_string();
            }
        }
        let mut req_headers: Vec<(String, String)> = headers.to_vec();
        for h in req_headers.iter_mut() {
            if self.stash.contains_str(&h.1) {
                h.1 = self.stash.get_value(&h.1).map_err(CallError::Other)?.java_string();
            }
        }
        let result = self.create_entity(bodies, &req_headers).and_then(|entity| {
            build_and_send(self.spec, &self.host, &mut self.rng, api, method, req_params, entity, &req_headers, selector, &self.node_version)
        });
        let (outcome, resp) = match result {
            Ok((resp, ok)) => (if ok { Ok(()) } else { Err(()) }, Some(resp)),
            Err(e) => {
                // a bad exception leaves the last response null
                self.response = None;
                self.stash.stash_value("body", Value::Null);
                return Err(CallError::Other(e));
            }
        };
        let resp = resp.expect("response");
        self.stash.stash_value("body", resp.body_value());
        if !req_headers.is_empty() {
            self.stash.stash_value("request_headers", Value::Map(req_headers.iter().map(|(k, v)| (k.clone(), Value::Str(v.clone()))).collect()));
        }
        match outcome {
            Ok(()) => {
                self.response = Some(resp);
                Ok(())
            }
            Err(()) => {
                let copy = TestResponse { raw: clone_response(&resp.raw), parsed: resp.parsed.clone() };
                self.response = Some(resp);
                Err(CallError::Response(copy))
            }
        }
    }

    fn create_entity(&self, bodies: &[Value], headers: &[(String, String)]) -> Result<Option<(Vec<u8>, String)>, Fail> {
        if bodies.is_empty() {
            return Ok(None);
        }
        // headers.get("Content-Type"): a case-sensitive HashMap lookup in ES
        let declared = headers.iter().find(|(k, _)| k == "Content-Type").map(|(_, v)| v.as_str());
        let media = match declared.and_then(xcontent_type) {
            None | Some(XType::Json) => "application/json",
            Some(_) => return Err(format!("runner: request bodies in [{}] are not supported (JSON only)", declared.unwrap_or_default())),
        };
        let mut out = String::new();
        for (i, b) in bodies.iter().enumerate() {
            let replaced = self.stash.replace_stashed_values(b)?;
            write_json(&replaced, &mut out);
            if bodies.len() > 1 || i > 0 {
                out.push('\n');
            }
        }
        Ok(Some((out.into_bytes(), format!("{media}; charset=UTF-8"))))
    }
}

fn clone_response(r: &Response) -> Response {
    Response { method: r.method.clone(), status: r.status, reason: r.reason.clone(), headers: r.headers.clone(), body: r.body.clone() }
}

/// ClientYamlTestClient.callApi plus the low-level client's request
/// execution (ignore codes, success status). Returns the response and
/// whether the client considers it successful.
#[allow(clippy::too_many_arguments)]
pub fn build_and_send(
    spec: &RestSpec,
    host: &str,
    rng: &mut Rng,
    api_name: &str,
    method: Option<&str>,
    params: Vec<(String, String)>,
    entity: Option<(Vec<u8>, String)>,
    headers: &[(String, String)],
    selector: &[NodeSelector],
    node_version: &str,
) -> Result<(TestResponse, bool), Fail> {
    let api = spec.apis.get(api_name).ok_or_else(|| {
        format!(
            "Rest api [{api_name}] cannot be found in the rest spec. Either it doesn't exist or is missing from the test classpath. Check the 'restResources' block of your project's build.gradle file."
        )
    })?;
    let mut required: Vec<&String> = api.params.iter().filter(|(_, r)| **r).map(|(k, _)| k).collect();
    let keys: HashSet<String> = params.iter().map(|(k, _)| k.clone()).collect();
    let best = api.best_matching_paths(&keys)?;
    let path = best[rng.below(best.len())];
    let mut path_parts: Vec<(String, String)> = Vec::new();
    let mut query: Vec<(String, String)> = Vec::new();
    for (k, v) in params {
        if path.parts.contains(&k) {
            path_parts.push((k, v));
        } else if api.params.contains_key(&k) || spec.is_global_parameter(&k) || spec.is_client_parameter(&k) {
            required.retain(|r| **r != k);
            query.push((k, v));
        } else {
            return Err(format!("path/param [{k}] not supported by [{}] api", api.name));
        }
    }
    if !required.is_empty() {
        return Err(format!(
            "missing required parameter: [{}] by [{}] api",
            required.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "),
            api.name
        ));
    }
    if path.parts.len() != path_parts.len() {
        return Err(format!("provided path parts don't match the best matching path: {:?} - {:?}", path.parts, path_parts));
    }
    let mut final_path = path.path.clone();
    for (k, v) in &path_parts {
        final_path = final_path.replace(&format!("{{{k}}}"), &encode_path_part(v));
    }
    let mut entity = entity;
    let request_method: String = if let Some(m) = method {
        if !path.methods.iter().any(|x| x == m) {
            return Err(format!("method [{m}] is not supported by path [{}]. Supported methods: {:?}", path.path, path.methods));
        }
        m.to_string()
    } else if let Some((bytes, ct)) = &entity {
        if api.body == Body::NotSupported {
            return Err(format!("body is not supported by [{}] api", api.name));
        }
        let as_source = path.methods.iter().any(|m| m == "GET")
            && bytes.len() <= 2000
            && (ct.starts_with("application/json") || ct.starts_with("application/yaml"))
            && !rng.frequently()
            && format!("source={}", form_encode(&String::from_utf8_lossy(bytes))).len() < 3000;
        if as_source {
            query.push(("source".into(), String::from_utf8_lossy(bytes).to_string()));
            query.push(("source_content_type".into(), ct.clone()));
            entity = None;
            "GET".into()
        } else {
            path.methods[rng.below(path.methods.len())].clone()
        }
    } else {
        if api.body == Body::Required {
            return Err(format!("body is required by [{}] api", api.name));
        }
        path.methods[rng.below(path.methods.len())].clone()
    };
    // node selectors: a single node, known version
    for s in selector {
        let keep = match s {
            NodeSelector::VersionCurrent => node_version == CURRENT_VERSION,
            NodeSelector::VersionOriginal => node_version != CURRENT_VERSION,
            NodeSelector::Attribute(k, v) => {
                return Err(format!("expected [attributes] metadata to be set for node selector [{k}={v}] (node sniffing is not supported)"))
            }
        };
        if !keep {
            return Err(format!("NodeSelector [{s:?}] rejected all nodes"));
        }
    }
    // RestClient: the client-side ignore parameter, HEAD ignores 404
    let mut ignore: Vec<u16> = Vec::new();
    if let Some(i) = query.iter().position(|(k, _)| k == "ignore") {
        let (_, v) = query.remove(i);
        for code in v.split(',') {
            ignore.push(code.trim().parse().map_err(|_| format!("ignore value should be a number, found [{v}] instead"))?);
        }
    }
    if request_method == "HEAD" {
        ignore.push(404);
    }
    let mut url = final_path;
    if !query.is_empty() {
        url.push('?');
        url.push_str(&query.iter().map(|(k, v)| format!("{}={}", form_encode(k), form_encode(v))).collect::<Vec<_>>().join("&"));
    }
    let mut hdrs: Vec<(String, String)> = headers.to_vec();
    if let Some((_, ct)) = &entity {
        if !hdrs.iter().any(|(k, _)| k.eq_ignore_ascii_case("Content-Type")) {
            hdrs.push(("Content-Type".into(), ct.clone()));
        }
    }
    let raw = http::request(host, &request_method, &url, &hdrs, entity.as_ref().map(|(b, _)| b.as_slice()))?;
    let ok = raw.status < 300 || ignore.contains(&raw.status);
    Ok((TestResponse::new(raw)?, ok))
}

// ------------------------------------------------------------ prerequisites

pub enum Outcome {
    Run,
    Skip(String),
}

pub fn evaluate_prereq(p: &Prereq, info: &ClusterInfo, spec: &RestSpec, description: &str) -> Result<Outcome, Fail> {
    if p.is_empty() {
        return Ok(Outcome::Run);
    }
    for c in &p.requires {
        if !criterion(c, info, spec)? {
            return Ok(Outcome::Skip(p.build_message(description, false)));
        }
    }
    for c in &p.skip {
        if criterion(c, info, spec)? {
            return Ok(Outcome::Skip(p.build_message(description, true)));
        }
    }
    Ok(Outcome::Run)
}

fn criterion(c: &Criterion, info: &ClusterInfo, spec: &RestSpec) -> Result<bool, Fail> {
    Ok(match c {
        Criterion::True => true,
        Criterion::False => false,
        Criterion::HasXPack => info.has_xpack,
        Criterion::ClusterFeaturesAll(fs) => {
            for f in fs {
                if !info.has_feature(f, false)? {
                    return Ok(false);
                }
            }
            true
        }
        Criterion::ClusterFeaturesAny(fs, all_nodes) => {
            for f in fs {
                if info.has_feature(f, !all_nodes)? {
                    return Ok(true);
                }
            }
            false
        }
        Criterion::Os(list) => list.iter().any(|o| *o == info.os),
        Criterion::KnownIssues(issues) => {
            for (feature, fixed_by) in issues {
                if info.has_feature(feature, true)? && !info.has_feature(fixed_by, false)? {
                    return Ok(true);
                }
            }
            false
        }
        Criterion::RequireCapabilities(checks) => {
            for ch in checks {
                if !capabilities(info, spec, ch, false)?.unwrap_or(false) {
                    return Ok(false);
                }
            }
            true
        }
        Criterion::SkipCapabilities(checks) => {
            for ch in checks {
                if capabilities(info, spec, ch, true)?.unwrap_or(true) {
                    return Ok(true);
                }
            }
            false
        }
    })
}

/// clusterHasCapabilities on a single node: Some(supported), or None when
/// the node cannot tell (a 4xx from the capabilities API).
fn capabilities(info: &ClusterInfo, spec: &RestSpec, ch: &CapabilitiesCheck, _any: bool) -> Result<Option<bool>, Fail> {
    let mut params = vec![("method".to_string(), ch.method.clone()), ("path".to_string(), ch.path.clone())];
    if let Some(p) = ch.parameters.as_ref().filter(|p| !p.is_empty()) {
        params.push(("parameters".into(), p.clone()));
    }
    if let Some(c) = ch.capabilities.as_ref().filter(|c| !c.is_empty()) {
        params.push(("capabilities".into(), c.clone()));
    }
    params.push(("local_only".into(), "true".into()));
    let mut rng = Rng::new(0);
    let (resp, ok) = build_and_send(spec, &info.capabilities_host, &mut rng, "capabilities", None, params, None, &[], &[], CURRENT_VERSION)?;
    if !ok {
        if resp.status() / 100 == 4 {
            return Ok(None);
        }
        return Err(format!("capabilities check failed with status [{}]", resp.status()));
    }
    Ok(match resp.evaluate("supported", &Stash::default())? {
        Some(Value::Bool(b)) => Some(b),
        _ => None,
    })
}

// ------------------------------------------------------------- execution

const CATCHES: &[(&str, &str)] = &[
    ("bad_request", "400"),
    ("unauthorized", "401"),
    ("forbidden", "403"),
    ("missing", "404"),
    ("request_timeout", "408"),
    ("conflict", "409"),
    ("gone", "410"),
    ("unavailable", "503"),
    ("request", "4xx|5xx"),
];

fn catch_matches(name: &str, status: u16) -> bool {
    match name {
        "request" => status >= 400 && ![400, 401, 403, 404, 408, 409, 410].contains(&status),
        other => CATCHES.iter().find(|(n, _)| *n == other).and_then(|(_, c)| c.parse::<u16>().ok()) == Some(status),
    }
}

fn format_status_message(d: &DoSection, resp: &TestResponse, expected: &str) -> String {
    let mut api = d.api.clone();
    if api == "raw" {
        let get = |k: &str| d.params.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap_or_else(|| "null".into());
        api.push_str(&format!("[method={} path={}]", get("method"), get("path")));
    }
    format!(
        "expected [{expected}] status code but api [{api}] returned [{} {}] [{}]",
        resp.status(),
        resp.raw.reason,
        resp.body_string()
    )
}

/// Execute one section; Err is the failure the error collector records.
pub fn execute(ctx: &mut Context, section: &Exec) -> Result<(), Fail> {
    match section {
        Exec::Do(d) => execute_do(ctx, d),
        Exec::Set { pairs, .. } => {
            for (field, key) in pairs {
                let v = ctx.response_value(field)?.unwrap_or(Value::Null);
                ctx.stash.stash_value(key, v);
            }
            Ok(())
        }
        Exec::TransformAndSet { pairs, .. } => {
            for (key, expr) in pairs {
                let mut value = expr.clone();
                if expr.starts_with("#base64EncodeCredentials(") && expr.ends_with(')') {
                    let inner = &expr["#base64EncodeCredentials(".len()..expr.rfind(')').unwrap_or(expr.len())];
                    let parts: Vec<&str> = inner.split(',').collect();
                    if parts.len() != 2 {
                        return Err("base64EncodeCredentials requires a username/id and a password parameters".into());
                    }
                    let a = ctx.response_value(parts[0].trim())?.unwrap_or(Value::Null).java_string();
                    let b = ctx.response_value(parts[1].trim())?.unwrap_or(Value::Null).java_string();
                    value = base64(format!("{a}:{b}").as_bytes());
                }
                ctx.stash.stash_value(key, Value::Str(value));
            }
            Ok(())
        }
        Exec::Assert(a) => execute_assert(ctx, a),
    }
}

fn execute_do(ctx: &mut Context, d: &DoSection) -> Result<(), Fail> {
    if d.catch.as_deref() == Some("param") {
        return Ok(());
    }
    match ctx.call_api(&d.api, d.method.as_deref(), &d.params, &d.bodies, &d.headers, &d.node_selector) {
        Ok(()) => {
            let resp = ctx.response.as_ref().expect("response");
            if let Some(c) = d.catch.as_deref().filter(|c| !c.is_empty()) {
                let expected = if let Some((_, code)) = CATCHES.iter().find(|(n, _)| *n == c) {
                    code.to_string()
                } else if c.starts_with('/') && c.ends_with('/') {
                    "4xx|5xx".to_string()
                } else {
                    return Err(format!("catch value [{c}] not supported"));
                };
                return Err(format_status_message(d, resp, &expected));
            }
            let product = resp.raw.header_values("X-elastic-product");
            if product.is_empty() {
                if ctx.relax_product_header {
                    ctx.product_header_relaxed += 1;
                } else {
                    return Err("Response is missing required X-Elastic-Product response header".into());
                }
            } else if !product.iter().any(|h| h == "Elasticsearch") {
                return Err(bad_headers(&product, &format!(
                    "did not get expected product header [Elasticsearch], found header{}",
                    if product.len() > 1 { "s" } else { "" }
                )));
            }
            let warnings = resp.raw.header_values("Warning");
            check_warnings(d, &warnings)
        }
        Err(CallError::Response(resp)) => {
            let Some(c) = d.catch.as_deref().filter(|c| !c.is_empty()) else {
                return Err(format_status_message(d, &resp, "2xx"));
            };
            if CATCHES.iter().any(|(n, _)| *n == c) {
                if catch_matches(c, resp.status()) {
                    return Ok(());
                }
                let code = CATCHES.iter().find(|(n, _)| *n == c).map(|(_, x)| *x).unwrap_or_default();
                return Err(format_status_message(d, &resp, code));
            }
            if c.len() > 2 && c.starts_with('/') && c.ends_with('/') {
                if resp.status() < 400 {
                    return Err(format_status_message(d, &resp, "4xx|5xx"));
                }
                let error = ctx.response_value("error")?;
                let Some(error) = error else { return Err("error was expected in the response".into()) };
                // the pattern between the slashes, trimmed: the reference
                // passes `/ Unexpected token \[START_ARRAY\]/`
                // (indices.put_alias/10_basic) on a reason that starts with
                // "Unexpected", which no untrimmed pattern finds
                let pattern = c[1..c.len() - 1].trim();
                let re = java_regex(pattern, false)?;
                if !re.is_match(&error.java_string()) {
                    return Err(format!(
                        "the error message was expected to match the provided regex but didn't\nExpected: matches [{}]\n     but: was [{}]",
                        pattern,
                        error.java_string()
                    ));
                }
                return Ok(());
            }
            Err(format!("catch value [{c}] not supported"))
        }
        Err(CallError::Other(e)) => Err(e),
    }
}

fn bad_headers(headers: &[String], message: &str) -> String {
    let mut sb = format!("{message} [\n");
    for h in headers {
        sb.push_str(&format!("\t{h}\n"));
    }
    sb.push_str("]\n");
    sb
}

/// A Java regex used with Matcher.find(), for Rust's engine; COMMENTS maps
/// to verbose mode. Java's `$` (without MULTILINE) also matches before a
/// line terminator that ends the input, where Rust's matches only at the
/// very end; with no lookahead in Rust's engine, `$` becomes "an optional
/// final terminator, then the end". For find() the outcome is the same
/// unless the pattern goes on to match that terminator after `$`.
pub fn java_regex(pattern: &str, comments: bool) -> Result<Regex, Fail> {
    let translated = java_dollar_for_find(pattern);
    let p = if comments { format!("(?x){translated}") } else { translated };
    Regex::new(&p).map_err(|e| format!("runner: the Java regex [{pattern}] is not supported by the regex engine: {e}"))
}

fn java_dollar_for_find(pattern: &str) -> String {
    const JAVA_END: &str = r"(?:\r\n|[\n\r\x{85}\x{2028}\x{2029}])?\z";
    let mut out = String::with_capacity(pattern.len() + 16);
    let mut chars = pattern.chars().peekable();
    let mut class_depth = 0usize;
    while let Some(c) = chars.next() {
        match c {
            // \Q...\E (to the end when unterminated) is a literal; Rust's
            // engine has no quoting, so it is escaped instead
            '\\' if chars.peek() == Some(&'Q') => {
                chars.next();
                let mut lit = String::new();
                while let Some(q) = chars.next() {
                    if q == '\\' && chars.peek() == Some(&'E') {
                        chars.next();
                        break;
                    }
                    lit.push(q);
                }
                // COMMENTS does not apply inside a quote: keep its spaces and #
                for q in lit.chars() {
                    if q.is_whitespace() || q == '#' {
                        out.push_str(&format!("\\x{{{:x}}}", q as u32));
                    } else {
                        out.push_str(&regex::escape(&q.to_string()));
                    }
                }
            }
            '\\' => match chars.next() {
                // Java reads `\<` and `\>` as the literal characters; Rust's
                // engine reads them as word boundaries
                Some(n @ ('<' | '>')) => out.push(n),
                Some(n) => {
                    out.push(c);
                    out.push(n);
                }
                None => out.push(c),
            },
            '[' => {
                class_depth += 1;
                out.push(c);
                // a `]` right after `[` or `[^` is a literal
                if chars.peek() == Some(&'^') {
                    out.push(chars.next().unwrap_or('^'));
                }
                if chars.peek() == Some(&']') {
                    out.push(chars.next().unwrap_or(']'));
                }
            }
            ']' if class_depth > 0 => {
                class_depth -= 1;
                out.push(c);
            }
            '$' if class_depth == 0 => out.push_str(JAVA_END),
            _ => out.push(c),
        }
    }
    out
}

/// Java's `\<` and `\>` are the literal characters, where Rust's engine
/// reads word boundaries; other escapes pass through.
fn java_angle_escapes(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len());
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some(n @ ('<' | '>')) => out.push(n),
            Some(n) => {
                out.push(c);
                out.push(n);
            }
            None => out.push(c),
        }
    }
    out
}

/// A Java regex used with Matcher.matches(): the whole input, so `$` needs
/// no translation.
fn full_match(re_src: &str) -> Result<Regex, Fail> {
    let translated = java_angle_escapes(re_src);
    Regex::new(&format!("^(?:{translated})$")).map_err(|e| format!("runner: the Java regex [{re_src}] is not supported by the regex engine: {e}"))
}

// HeaderWarning: the warn-agent pattern and the warning-value encoding
fn warning_header_re() -> &'static Regex {
    static R: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    R.get_or_init(|| {
        Regex::new(concat!(
            r#"(?s)^299 Elasticsearch-(?:\d+\.\d+\.\d+(?:-(?:alpha|beta|rc)\d+)?(?:-SNAPSHOT)?-)?(?:[a-f0-9]{7,40}|unknown) "#,
            r#""(?P<q>.*)"( "(?:Mon|Tue|Wed|Thu|Fri|Sat|Sun), \d{2} (?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) \d{4} \d{2}:\d{2}:\d{2} GMT")?$"#
        ))
        .expect("regex")
    })
}

fn qdtext_char(c: char) -> bool {
    let u = c as u32;
    u == 0x09 || u == 0x20 || u == 0x21 || (0x23..=0x5B).contains(&u) || (0x5D..=0x7E).contains(&u) || (0x80..=0xFF).contains(&u)
}

fn warning_header_pattern_matches(h: &str) -> bool {
    match warning_header_re().captures(h) {
        Some(c) => c["q"].replace(['"', '\\'], "").chars().all(qdtext_char),
        None => false,
    }
}

fn extract_warning_value(h: &str) -> String {
    let first = h.find('"').map(|i| i + 1).unwrap_or(0);
    let last = h.len().saturating_sub(1).max(first);
    let mut v = h[first..last].to_string();
    static LOC: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let loc = LOC.get_or_init(|| Regex::new(r"^\[.*?]\[-?\d+:-?\d+] ").expect("regex"));
    if let Some(m) = loc.find(&v) {
        v = v[m.end()..].to_string();
    }
    v
}

fn does_not_need_encoding(u: u32) -> bool {
    matches!(u, 0x09 | 0x20 | 0x21 | 0x5C | 0x22 | 0x23..=0x24 | 0x26..=0x5B | 0x5D..=0x7E | 0x80..=0xFF)
}

pub fn escape_and_encode(s: &str) -> String {
    let escaped: String = s.chars().flat_map(|c| if c == '\\' || c == '"' { vec!['\\', c] } else { vec![c] }).collect();
    let mut out = String::new();
    let chars: Vec<char> = escaped.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if does_not_need_encoding(chars[i] as u32) {
            out.push(chars[i]);
            i += 1;
        } else {
            let start = i;
            while i < chars.len() && !does_not_need_encoding(chars[i] as u32) {
                i += 1;
            }
            let run: String = chars[start..i].iter().collect();
            for b in run.bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

const LEGACY_TEMPLATE_DEPRECATION: &str = "Legacy index templates are deprecated in favor of composable templates.";

fn check_warnings(d: &DoSection, warning_headers: &[String]) -> Result<(), Fail> {
    let mut unexpected = Vec::new();
    let mut unmatched = Vec::new();
    let allowed: Vec<String> = d.allowed_warnings.iter().map(|w| escape_and_encode(w)).collect();
    let mut expected: Vec<String> = Vec::new();
    for w in &d.warnings {
        let e = escape_and_encode(w);
        if !expected.contains(&e) {
            expected.push(e);
        }
    }
    let allowed_re: Vec<Regex> = d.allowed_warnings_regex.iter().map(|p| full_match(p)).collect::<Result<_, _>>()?;
    let mut expected_re: Vec<(String, Regex)> =
        d.warnings_regex.iter().map(|p| full_match(p).map(|r| (p.clone(), r))).collect::<Result<_, _>>()?;
    for h in warning_headers {
        if !warning_header_pattern_matches(h) {
            unmatched.push(h.clone());
            continue;
        }
        let msg = extract_warning_value(h);
        if allowed.contains(&msg) {
            continue;
        }
        if let Some(i) = expected.iter().position(|e| *e == msg) {
            expected.remove(i);
            continue;
        }
        let mut matched = false;
        if let Some(i) = expected_re.iter().position(|(_, r)| r.is_match(&msg)) {
            expected_re.remove(i);
            matched = true;
        }
        if allowed_re.iter().any(|r| r.is_match(&msg)) {
            matched = true;
        }
        if !matched {
            unexpected.push(h.clone());
        }
    }
    unexpected.retain(|w| !w.ends_with(&format!("{LEGACY_TEMPLATE_DEPRECATION}\"")));
    let missing_re: Vec<String> = expected_re.into_iter().map(|(p, _)| p).collect();
    if unexpected.is_empty() && unmatched.is_empty() && expected.is_empty() && missing_re.is_empty() {
        return Ok(());
    }
    let mut msg = format!("{}[{:?}]: ", d.api, d.params);
    let plural = |n: usize| if n > 1 { "s" } else { "" };
    if !unexpected.is_empty() {
        msg.push_str(&bad_headers(&unexpected, &format!("got unexpected warning header{}", plural(unexpected.len()))));
    }
    if !unmatched.is_empty() {
        msg.push_str(&bad_headers(&unmatched, &format!("got unmatched warning header{}", plural(unmatched.len()))));
    }
    if !expected.is_empty() {
        msg.push_str(&bad_headers(&expected, &format!("did not get expected warning header{}", plural(expected.len()))));
    }
    if !missing_re.is_empty() {
        msg.push_str(&bad_headers(
            &missing_re,
            &format!("the following regular expression{} did not match any warning header", plural(missing_re.len())),
        ));
    }
    Err(msg)
}

// ------------------------------------------------------------ assertions

fn execute_assert(ctx: &mut Context, a: &Assertion) -> Result<(), Fail> {
    let actual = if ctx.stash.is_stashed_value(&a.field) {
        Some(ctx.stash.get_value(&a.field)?)
    } else {
        ctx.response_value(&a.field)?
    };
    let expected = match &a.expected {
        m @ Value::Map(_) => ctx.stash.replace_stashed_values(m)?,
        e if ctx.stash.contains_stashed_value(e) => ctx.stash.get_value(e.as_str().unwrap_or_default())?,
        e => e.clone(),
    };
    do_assert(&a.kind, &a.field, actual.filter(|v| !matches!(v, Value::Null)), expected)
}

fn do_assert(kind: &AssertKind, field: &str, actual: Option<Value>, expected: Value) -> Result<(), Fail> {
    match kind {
        AssertKind::Match => assert_matches(field, actual.as_ref(), &expected),
        AssertKind::IsTrue => {
            let msg = format!("field [{field}] doesn't have a true value");
            let Some(v) = actual else { return Err(msg) };
            let s = v.java_string();
            if s.is_empty() || s.eq_ignore_ascii_case("false") || s == "0" {
                return Err(format!("{msg}\nExpected: not \"{s}\""));
            }
            Ok(())
        }
        AssertKind::IsFalse => match actual {
            None => Ok(()),
            Some(v) => {
                let s = v.java_string();
                if s.is_empty() || s.eq_ignore_ascii_case("false") || s == "0" {
                    Ok(())
                } else {
                    Err(format!("field [{field}] has a true value but it shouldn't\n     but: was \"{s}\""))
                }
            }
        },
        AssertKind::Exists => actual.map(|_| ()).ok_or_else(|| format!("field [{field}] does not exist")),
        AssertKind::NotExists => match actual {
            None => Ok(()),
            Some(v) => Err(format!("field [{field}] exists, but should not.\n     but: was <{}>", v.java_string())),
        },
        AssertKind::Length => {
            let n = expected.int_value().unwrap_or_default() as usize;
            let msg = || format!("field [{field}] doesn't have length [{}]", expected.java_string());
            let len = match &actual {
                Some(Value::Str(s)) => s.encode_utf16().count(),
                Some(Value::List(l)) => l.len(),
                Some(Value::Map(m)) => m.len(),
                other => {
                    return Err(format!(
                        "value is of unsupported type [{}]",
                        other.as_ref().map(Value::class_name).unwrap_or("null")
                    ))
                }
            };
            if len == n {
                Ok(())
            } else {
                Err(format!("{}\nExpected: <{n}>\n     but: was <{len}>", msg()))
            }
        }
        AssertKind::Gt | AssertKind::Gte | AssertKind::Lt | AssertKind::Lte => {
            let (word, ok): (&str, fn(std::cmp::Ordering) -> bool) = match kind {
                AssertKind::Gt => ("greater than", |o| o.is_gt()),
                AssertKind::Gte => ("greater than or equal to", |o| o.is_ge()),
                AssertKind::Lt => ("less than", |o| o.is_lt()),
                _ => ("less than or equal to", |o| o.is_le()),
            };
            let Some(act) = actual.filter(Value::is_comparable) else {
                return Err(format!("value of [{field}] is not comparable (got [null])"));
            };
            let exp = match (&act, &expected) {
                (Value::Long(_), Value::Int(i)) => Value::Long(*i as i64),
                _ => expected.clone(),
            };
            let msg = format!("field [{field}] is not {word} [{}]", expected.java_string());
            match act.java_compare(&exp) {
                Ok(o) if ok(o) => Ok(()),
                Ok(_) => Err(format!("{msg}\n     but: was <{}>", act.java_string())),
                Err(e) => Err(format!("cast error while checking ({msg}): java.lang.ClassCastException: {e}")),
            }
        }
        AssertKind::Contains => match (&expected, &actual) {
            (Value::Map(exp), Some(Value::List(list))) => {
                let candidates: Vec<&Vec<(String, Value)>> = list
                    .iter()
                    .filter_map(|e| match e {
                        Value::Map(m) => Some(m),
                        _ => None,
                    })
                    .filter(|m| exp.iter().all(|(k, _)| m.iter().any(|(k2, _)| k2 == k)))
                    .collect();
                if candidates.is_empty() {
                    return Err(format!(
                        "{field} expected to be a list with at least one object that has keys: [{}] but it was {}",
                        exp.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(", "),
                        Value::List(list.clone()).java_string()
                    ));
                }
                let any = candidates
                    .iter()
                    .any(|m| exp.iter().all(|(k, v)| m.iter().any(|(k2, v2)| k2 == k && v.java_equals(v2))));
                if any {
                    Ok(())
                } else {
                    Err(format!("{field} expected to be a list with at least on object that matches {}", expected.java_string()))
                }
            }
            (Value::Str(e), Some(Value::Str(a))) => {
                if a.contains(e.as_str()) {
                    Ok(())
                } else {
                    Err(format!("Expected: a string containing \"{e}\"\n     but: was \"{a}\""))
                }
            }
            _ => Err("'contains' only supports checking an object against a list of objects or a string against a string".into()),
        },
        AssertKind::CloseTo(error) => {
            let Some(e) = expected.double_value() else {
                return Err(format!("Expected value should be a number, but was [{}], which is not a number", expected.java_string()));
            };
            match actual.as_ref().and_then(Value::double_value) {
                Some(a) if (a - e).abs() <= *error => Ok(()),
                Some(a) => Err(format!("Expected: a numeric value within <{error}> of <{e}>\n     but: <{a}> differed by <{}>", (a - e).abs() - error)),
                None => Err(format!(
                    "expected a value close to {} but got {}, which is not a number",
                    expected.java_string(),
                    actual.map(|v| v.java_string()).unwrap_or_else(|| "null".into())
                )),
            }
        }
        AssertKind::IsAfter => {
            let Some(act) = actual else { return Err(format!("field [{field}] is null")) };
            let a = parse_instant(&act.java_string())
                .ok_or_else(|| format!("field [{field}] cannot be parsed to Instant, got [{}]", act.java_string()))?;
            let e = parse_instant(&expected.java_string())
                .ok_or_else(|| format!("value to test against [{}] cannot be parsed to Instant", expected.java_string()))?;
            if a > e {
                Ok(())
            } else {
                Err(format!("field [{field}] should be after [{}], but was not", act.java_string()))
            }
        }
        AssertKind::MatchesInAnyOrder => {
            let (Some(Value::List(act)), Value::List(exp)) = (&actual, &expected) else {
                if !matches!(actual, Some(Value::List(_))) && !matches!(expected, Value::List(_)) {
                    return assert_matches(field, actual.as_ref(), &expected);
                }
                if !matches!(actual, Some(Value::List(_))) {
                    return Err(format!("field [{field}] expected to be a list but was [{}]", actual.map(|v| v.java_string()).unwrap_or_default()));
                }
                return Err(format!("field [{field}] expected value must be a list but was [{}]", expected.java_string()));
            };
            let mut remaining = act.clone();
            for e in exp {
                match remaining.iter().position(|a| assert_matches(field, Some(a), e).is_ok()) {
                    Some(i) => {
                        remaining.remove(i);
                    }
                    None => {
                        return Err(format!(
                            "field [{field}] expected to contain the same values in any order but no value matched [{}] in [{}]",
                            e.java_string(),
                            Value::List(act.clone()).java_string()
                        ))
                    }
                }
            }
            if remaining.is_empty() {
                Ok(())
            } else {
                Err(format!(
                    "field [{field}] expected to contain the same values in any order but contained unexpected values {}",
                    Value::List(remaining).java_string()
                ))
            }
        }
    }
}

/// MatchAssertion.assertMatches
pub fn assert_matches(field: &str, actual: Option<&Value>, expected: &Value) -> Result<(), Fail> {
    if let Value::Str(s) = expected {
        let t = s.trim();
        if t.len() > 2 && t.starts_with('/') && t.ends_with('/') {
            let Some(Value::Str(a)) = actual else {
                return Err(format!(
                    "field [{field}] was expected to be of type String but is an instanceof [{}]",
                    actual.map(Value::class_name).unwrap_or("null")
                ));
            };
            let re = java_regex(&t[1..t.len() - 1], true)?;
            if re.is_match(a) {
                return Ok(());
            }
            return Err(format!(
                "field [{field}] was expected to match the provided regex but didn't\nExpected: matches [{}]\n     but: was \"{a}\"",
                &t[1..t.len() - 1]
            ));
        }
    }
    if matches!(expected, Value::Null) {
        return match actual {
            None => Ok(()),
            Some(a) => Err(format!("field [{field}] should be null but was [{}]", a.java_string())),
        };
    }
    let Some(actual) = actual else { return Err(format!("field [{field}] is null")) };
    if std::mem::discriminant(actual) != std::mem::discriminant(expected) && actual.is_number() && expected.is_number() {
        let (a, e) = (actual.double_value().unwrap_or(f64::NAN), expected.double_value().unwrap_or(f64::NAN));
        if a == e || (a.is_nan() && e.is_nan()) {
            return Ok(());
        }
        return Err(format!("field [{field}] doesn't match the expected value\nExpected: <{e}>\n     but: was <{a}>"));
    }
    if actual.java_equals(expected) {
        Ok(())
    } else {
        Err(format!(
            "field [{field}] does not match the expected value\nExpected: <{}>\n     but: was <{}>",
            expected.java_string(),
            actual.java_string()
        ))
    }
}

/// Instant.parse (ISO-8601 with an offset) as nanoseconds since the epoch.
fn parse_instant(s: &str) -> Option<i128> {
    let re = Regex::new(r"^(-?\d{4,})-(\d{2})-(\d{2})T(\d{2}):(\d{2})(?::(\d{2})(?:\.(\d{1,9}))?)?(Z|[+-]\d{2}:\d{2}(?::\d{2})?)$").ok()?;
    let c = re.captures(s)?;
    let n = |i: usize| c.get(i).map(|m| m.as_str().parse::<i64>().unwrap_or(0)).unwrap_or(0);
    let (y, m, d) = (n(1), n(2), n(3));
    // days from civil
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = if y2 >= 0 { y2 } else { y2 - 399 } / 400;
    let yoe = y2 - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let mut secs = days * 86400 + n(4) * 3600 + n(5) * 60 + n(6);
    let off = &c[8];
    if off != "Z" {
        let sign = if off.starts_with('-') { -1 } else { 1 };
        let parts: Vec<i64> = off[1..].split(':').map(|p| p.parse().unwrap_or(0)).collect();
        secs -= sign * (parts[0] * 3600 + parts.get(1).unwrap_or(&0) * 60 + parts.get(2).unwrap_or(&0));
    }
    let frac = c.get(7).map(|m| format!("{:0<9}", m.as_str()).parse::<i128>().unwrap_or(0)).unwrap_or(0);
    Some(secs as i128 * 1_000_000_000 + frac)
}

fn base64(input: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in input.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Run every section of a list, collecting failures as the error
/// collector does (execution goes on after a failure).
pub fn run_sections(ctx: &mut Context, suite_path: &str, sections: &[Exec], errors: &mut Vec<String>) {
    for s in sections {
        if let Err(e) = execute(ctx, s) {
            errors.push(format!("[{suite_path}:{}] {e}", s.line()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn java_dollar_matches_before_a_final_terminator() {
        // cat.aliases/10_basic and cat.indices/10_basic against real ES
        let re = java_regex("^  alias \\s+ index \\n\n     foo   \\s+ test  \\n\n     bar   \\s+ test2 $", true).unwrap();
        assert!(re.is_match("alias index\nfoo   test\nbar   test2\n"));
        let re = java_regex("^(foo)$", true).unwrap();
        assert!(re.is_match("foo\n") && re.is_match("foo") && re.is_match("foo\r\n"));
        assert!(!re.is_match("foo\n\n") && !re.is_match("foo\nbar"));
        // inside a class and escaped, `$` stays a literal
        assert!(java_regex("a[$]b", false).unwrap().is_match("a$b"));
        assert!(java_regex("a\\$", false).unwrap().is_match("a$x"));
        assert!(java_regex("[]$]x", false).unwrap().is_match("$x"));
        // \Q...\E is a literal, spaces kept under COMMENTS
        let re = java_regex("\\Q[a b]$\\E end", true).unwrap();
        assert!(re.is_match("[a b]$end") && !re.is_match("[ab]$end"));
        // matches() needs no translation
        assert!(!full_match("foo$").unwrap().is_match("foo\n"));
    }

    #[test]
    fn java_angle_escapes_are_literals() {
        // aggregations/pipeline: "path \[the_terms\>unknown_aggregation\]"
        let re = java_regex("path \\[a\\>b\\]\\;", false).unwrap();
        assert!(re.is_match("found for path [a>b];"));
        assert!(java_regex("\\<x", false).unwrap().is_match("<x"));
        assert!(full_match("a\\>b").unwrap().is_match("a>b"));
        assert!(full_match("a\\.b").unwrap().is_match("a.b") && !full_match("a\\.b").unwrap().is_match("axb"));
    }

    #[test]
    fn stash_and_paths() {
        let mut s = Stash::default();
        s.stash_value("id", Value::Int(5));
        s.stash_value("body", parse_json(r#"{"a":{"b.c":[1,{"d":"x"}]}}"#).unwrap());
        assert_eq!(s.get_value("$id").unwrap().java_string(), "5");
        assert_eq!(s.get_value("doc_${id}_\\${id}").unwrap().java_string(), "doc_5_${id}");
        assert_eq!(s.get_value("$body.a.b\\.c.1.d").unwrap().java_string(), "x");
        assert!(s.is_stashed_value("${id}"));
        assert!(!s.is_stashed_value("x${id}"));
        assert_eq!(parse_path("a\\b.c"), vec!["ab.c"]);
    }

    #[test]
    fn warnings_encoding() {
        assert_eq!(escape_and_encode("a \"b\" % é ✓"), "a \\\"b\\\" %25 é %E2%9C%93");
        let h = r#"299 Elasticsearch-9.6.0-abcdef1 "[types removal] x""#;
        assert!(warning_header_pattern_matches(h));
        assert_eq!(extract_warning_value(h), "[types removal] x");
    }

    #[test]
    fn match_semantics() {
        assert!(assert_matches("f", Some(&Value::Double(1.0)), &Value::Int(1)).is_ok());
        assert!(assert_matches("f", Some(&Value::Str("abc".into())), &Value::Str("/ a b c /".into())).is_ok());
        let a = parse_json(r#"{"x":1}"#).unwrap();
        let e = parse_json(r#"{"x":1.0}"#).unwrap();
        assert!(assert_matches("f", Some(&a), &e).is_err());
        assert!(parse_instant("2020-01-01T00:00:01Z") > parse_instant("2020-01-01T00:00:00.5Z"));
    }
}
