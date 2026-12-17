// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   test/yaml-rest-runner/src/main/java/org/elasticsearch/test/rest/yaml/restspec/ClientYamlSuiteRestSpec.java
//   test/yaml-rest-runner/src/main/java/org/elasticsearch/test/rest/yaml/restspec/ClientYamlSuiteRestApi.java
//   test/yaml-rest-runner/src/main/java/org/elasticsearch/test/rest/yaml/restspec/ClientYamlSuiteRestApiParser.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The REST API specification (rest-api-spec/api/*.json): for every API its
// paths with their parts and methods, its parameters and whether it takes a
// body. The runner turns an API call of a test into an HTTP request with it.

use crate::value::{parse_json, Value};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub enum Body {
    NotSupported,
    Optional,
    Required,
}

#[derive(Clone, Debug)]
pub struct ApiPath {
    pub path: String,
    pub methods: Vec<String>,
    pub parts: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct RestApi {
    pub name: String,
    pub paths: Vec<ApiPath>,
    /// parameter name -> required
    pub params: BTreeMap<String, bool>,
    pub body: Body,
}

impl RestApi {
    /// getBestMatchingPaths: the paths all of whose parts are given, those
    /// using the most parts first-class.
    pub fn best_matching_paths(&self, given: &HashSet<String>) -> Result<Vec<&ApiPath>, String> {
        let candidates: Vec<(usize, &ApiPath)> = self
            .paths
            .iter()
            .filter_map(|p| {
                let matches = given.iter().filter(|g| p.parts.contains(g)).count();
                (matches == p.parts.len()).then_some((matches, p))
            })
            .collect();
        let Some(max) = candidates.iter().map(|(m, _)| *m).max() else {
            let mut sorted: Vec<_> = given.iter().cloned().collect();
            sorted.sort();
            return Err(format!("Unable to find a matching path for api [{}][{}]", self.name, sorted.join(", ")));
        };
        Ok(candidates.into_iter().filter(|(m, _)| *m == max).map(|(_, p)| p).collect())
    }
}

pub struct RestSpec {
    pub apis: BTreeMap<String, RestApi>,
    pub global_params: HashSet<String>,
}

pub const IGNORE_RESPONSE_CODES_PARAM: &str = "ignore";

impl RestSpec {
    pub fn is_global_parameter(&self, p: &str) -> bool {
        self.global_params.contains(p)
    }

    pub fn is_client_parameter(&self, p: &str) -> bool {
        p == IGNORE_RESPONSE_CODES_PARAM
    }

    pub fn load(dir: &Path) -> Result<RestSpec, String> {
        let mut spec = RestSpec { apis: BTreeMap::new(), global_params: HashSet::new() };
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        files.sort();
        for f in files {
            let text = std::fs::read_to_string(&f).map_err(|e| format!("{}: {e}", f.display()))?;
            let v = parse_json(&text).map_err(|e| format!("Can't parse rest spec file: [{}]: {e}", f.display()))?;
            let file_name = f.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
            if file_name == "_common.json" {
                if let Some(Value::Map(params)) = v.get("params") {
                    for (p, _) in params {
                        if !spec.global_params.insert(p.clone()) {
                            return Err(format!("Found duplicate global param [{p}]"));
                        }
                    }
                }
                continue;
            }
            let api = parse_api(&f, &v)?;
            let expected = file_name.trim_end_matches(".json");
            if api.name != expected {
                return Err(format!(
                    "found api [{}] in [{}]. Each api is expected to have the same name as the file that defines it.",
                    api.name,
                    f.display()
                ));
            }
            spec.apis.insert(api.name.clone(), api);
        }
        Ok(spec)
    }
}

fn parse_api(file: &Path, v: &Value) -> Result<RestApi, String> {
    let Value::Map(top) = v else { return Err(format!("Invalid rest spec file found at [{}]", file.display())) };
    let Some((name, def)) = top.first() else {
        return Err(format!("Invalid rest spec file found at [{}]. No API name found in file", file.display()));
    };
    if top.len() > 1 {
        return Err(format!("API [{name}] contains more then one namespace [{}]", file.display()));
    }
    let mut api = RestApi { name: name.clone(), paths: Vec::new(), params: BTreeMap::new(), body: Body::NotSupported };
    if let Some(Value::List(paths)) = def.get("url").and_then(|u| u.get("paths")) {
        for p in paths {
            let path = p.get("path").and_then(Value::as_str).unwrap_or_default().to_string();
            let methods: Vec<String> = match p.get("methods") {
                Some(Value::List(ms)) => ms.iter().filter_map(|m| m.as_str().map(str::to_string)).collect(),
                _ => return Err(format!("{name} API: expected [methods] field in rest api definition to hold an array")),
            };
            let mut seen = HashSet::new();
            for m in &methods {
                if !seen.insert(m) {
                    return Err(format!("{name} API: found duplicate method [{m}]"));
                }
            }
            let parts: Vec<String> = match p.get("parts") {
                Some(Value::Map(parts)) => parts.iter().map(|(k, _)| k.clone()).collect(),
                None => Vec::new(),
                Some(_) => return Err(format!("{name} API: expected [parts] field in rest api definition to hold an object")),
            };
            api.paths.push(ApiPath { path, methods, parts });
        }
    }
    if let Some(Value::Map(params)) = def.get("params") {
        for (p, d) in params {
            let required = matches!(d.get("required"), Some(Value::Bool(true)));
            api.params.insert(p.clone(), required);
        }
    }
    if let Some(body) = def.get("body").filter(|b| !matches!(b, Value::Null)) {
        api.body = if matches!(body.get("required"), Some(Value::Bool(true))) { Body::Required } else { Body::Optional };
    }
    Ok(api)
}
