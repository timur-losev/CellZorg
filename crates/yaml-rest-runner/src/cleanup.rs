// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   test/framework/src/main/java/org/elasticsearch/test/rest/ESRestTestCase.java
//     (initClient's product features, cleanUpCluster, ensureNoInitializingShards, wipeCluster,
//      waitForClusterUpdates, wipeSnapshots, performPostFeaturesReset, wipeDataStreams,
//      wipeAllIndices, wipeAllViews, wipeClusterSettings, deleteAllNodeShutdownMetadata,
//      isXPackTemplate, waitForClusterStateUpdatesToFinish)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The cluster wipe ES runs after every test. Like ESRestTestCase, it takes
// the x-pack path when a node of the target reports an x-pack module: the
// rest-api-spec suite's own test cluster has none, but the reference node is
// a default distribution, and only the x-pack path removes data streams
// (simulate.ingest/10_basic leaves one behind). The ILM, SLM, rollup, CCR and
// searchable snapshot wipes are not ported: the core suite creates none of
// those objects, so on a node with those features the wipe reports them in
// `unported` instead of skipping them silently.
//
// One rule is added for nodes that implement a subset of the API
// (TESTING.md section 3): when a step's request is answered with
// feature_not_supported, or the endpoint has no handler, the node cannot
// hold objects of that kind and the step is skipped; the skip is counted.
// The index wipe has no such escape, since indices always exist.
//
// A second rule: the data stream wipe runs on every target, not on the
// x-pack path only. A target without x-pack modules that serves the data
// streams module keeps a data stream a test leaves behind, and its write
// index then fails the index wipe of every later test (a wildcard expands
// to backing indices, and a write index cannot be deleted). A target
// without the module answers 400, 404 or 405, which skips the step.

use crate::http::{self, form_encode, Response};
use crate::value::{parse_json, Value};
use std::time::{Duration, Instant};

/// ESRestTestCase.ProductFeature, from the module names of every node
/// (initClient).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ProductFeatures {
    pub xpack: bool,
    pub ilm_slm: bool,
    pub rollups: bool,
    pub ccr: bool,
    pub shutdown: bool,
    pub searchable_snapshots: bool,
    pub serverless: bool,
}

impl ProductFeatures {
    pub fn from_modules<'m>(modules: impl IntoIterator<Item = &'m str>) -> ProductFeatures {
        let mut f = ProductFeatures::default();
        for m in modules {
            f.xpack |= m.starts_with("x-pack");
            f.ilm_slm |= m == "x-pack-ilm";
            f.rollups |= m == "x-pack-rollup";
            f.ccr |= m == "x-pack-ccr";
            f.shutdown |= m == "x-pack-shutdown";
            f.searchable_snapshots |= m == "searchable-snapshots";
            f.serverless |= m.starts_with("serverless-");
        }
        if f.serverless {
            f.ilm_slm = false;
            f.rollups = false;
            f.ccr = false;
        }
        f
    }

    /// LEGACY_TEMPLATES: every cluster but serverless
    fn legacy_templates(&self) -> bool {
        !self.serverless
    }

    /// wipes this runner has not ported, for features the node has
    pub fn unported(&self) -> Vec<&'static str> {
        let mut v = Vec::new();
        if self.rollups {
            v.push("wipeRollupJobs");
        }
        if self.ilm_slm {
            v.push("deleteAllSLMPolicies");
            v.push("deleteAllILMPolicies");
        }
        if self.searchable_snapshots {
            v.push("wipeSearchableSnapshotsIndices");
        }
        if self.ccr {
            v.push("deleteAllAutoFollowPatterns");
        }
        v
    }
}

/// ESRestTestCase.isXPackTemplate: templates x-pack installs and recreates
pub fn is_xpack_template(name: &str) -> bool {
    const PREFIXES: [&str; 10] =
        [".monitoring-", ".watch", ".triggered_watches", ".data-frame-", ".ml-", ".transform-", ".deprecation-", ".fleet-", "behavioral_analytics-", "profiling-"];
    if PREFIXES.iter().any(|p| name.starts_with(p)) || name.starts_with("elastic-connectors") {
        return true;
    }
    // internal component templates contain `@`
    if name.contains('@') && !name.ends_with("@custom") {
        return true;
    }
    if ["apm@", "apm-", "traces-apm", "metrics-apm", "logs-apm", ".slm-history", "ilm-history", "logs-elasticsearch.querylog"]
        .iter()
        .any(|p| name.starts_with(p))
    {
        return true;
    }
    matches!(
        name,
        ".watches"
            | "security_audit_log"
            | ".async-search"
            | ".profiling-ilm-lock"
            | "saml-service-provider"
            | "logs"
            | "logs-settings"
            | "logs-mappings"
            | "metrics"
            | "metrics-settings"
            | "metrics-tsdb-settings"
            | "metrics-mappings"
            | "synthetics"
            | "agentless"
            | "synthetics-settings"
            | "synthetics-mappings"
            | ".snapshot-blob-cache"
            | "logstash-index-template"
            | "security-index-template"
            | "data-streams-mappings"
            | "search-acl-filter"
            | ".kibana-reporting"
            | "ai-index-idx"
            | "ai-index-ds"
            | "ai-index-idx-managed"
            | "ai-index-ds-managed"
    )
}

pub struct Cleanup<'a> {
    pub host: &'a str,
    pub features: ProductFeatures,
    pub skipped_steps: usize,
}

fn error_type(r: &Response) -> Option<String> {
    let body = r.body.as_ref()?;
    let v = parse_json(&String::from_utf8_lossy(body)).ok()?;
    match v.get("error") {
        Some(Value::Map(_)) => v.get("error")?.get("type")?.as_str().map(str::to_string),
        Some(Value::Str(s)) => Some(s.clone()),
        _ => None,
    }
}

pub fn unsupported(r: &Response) -> bool {
    if r.status != 400 && r.status != 405 {
        return false;
    }
    let body = r.body.as_deref().map(String::from_utf8_lossy).unwrap_or_default();
    error_type(r).as_deref() == Some("feature_not_supported") || body.contains("no handler found for uri")
}

impl Cleanup<'_> {
    fn req(&self, method: &str, path: &str, body: Option<&str>) -> Result<Response, String> {
        let headers: Vec<(String, String)> = match body {
            Some(_) => vec![("Content-Type".into(), "application/json".into())],
            None => Vec::new(),
        };
        http::request(self.host, method, path, &headers, body.map(str::as_bytes))
    }

    fn fail(step: &str, r: &Response) -> String {
        format!(
            "cleanup [{step}]: [{} {}] [{}]",
            r.status,
            r.reason,
            r.body.as_deref().map(String::from_utf8_lossy).unwrap_or_default()
        )
    }

    /// ESRestTestCase.cleanUpCluster
    pub fn run(&mut self) -> Result<(), String> {
        self.ensure_no_initializing_shards()?;
        self.wipe_cluster()?;
        self.wait_for_pending_tasks()
    }

    fn ensure_no_initializing_shards(&mut self) -> Result<(), String> {
        let r = self.req("GET", "/_cluster/health?wait_for_no_initializing_shards=true&timeout=70s", None)?;
        if r.status >= 300 && !unsupported(&r) {
            return Err(Self::fail("ensureNoInitializingShards", &r));
        }
        Ok(())
    }

    fn wipe_cluster(&mut self) -> Result<(), String> {
        // waitForClusterUpdates
        let r = self.req("GET", "/_cluster/health?wait_for_events=languid", None)?;
        if unsupported(&r) {
            self.skipped_steps += 1;
        } else if r.status >= 300 {
            return Err(Self::fail("waitForClusterUpdates", &r));
        }
        self.wipe_snapshots()?;
        // resetFeatureStates() is true: performPostFeaturesReset
        let r = self.req("POST", "/_features/_reset?error_trace=true", None)?;
        if unsupported(&r) {
            self.skipped_steps += 1;
        } else if r.status >= 300 {
            return Err(Self::fail("performPostFeaturesReset", &r));
        }
        // wipeDataStreams: before the indices, so backing indices go with
        // their data stream. A 400 means the data streams module is absent.
        // Run on every target (the second rule above).
        {
            let r = self.req("DELETE", &format!("/_data_stream/*?expand_wildcards={}", form_encode("all")), None)?;
            if r.status >= 300 {
                let r2 = self.req("DELETE", "/_data_stream/*", None)?;
                if r2.status >= 300 && r2.status != 400 && !(404..=405).contains(&r2.status) {
                    return Err(Self::fail("wipeDataStreams", &r2));
                }
            }
        }
        self.wipe_all_indices()?;
        // wipeAllViews
        let r = self.req("GET", "/_query/view", None)?;
        if r.status < 300 {
            if let Some(Value::List(views)) = r.body.as_deref().and_then(|b| parse_json(&String::from_utf8_lossy(b)).ok()).and_then(|v| v.get("views").cloned()) {
                for view in views {
                    if matches!(view.get("reserved"), Some(Value::Bool(true))) {
                        continue;
                    }
                    if let Some(name) = view.get("name").and_then(Value::as_str) {
                        let d = self.req("DELETE", &format!("/_query/view/{name}"), None)?;
                        if d.status >= 300 && d.status != 404 {
                            return Err(Self::fail("wipeAllViews", &d));
                        }
                    }
                }
            }
        } else if r.status == 404 || unsupported(&r) {
            self.skipped_steps += 1;
        } else {
            return Err(Self::fail("wipeAllViews", &r));
        }
        if self.features.xpack {
            self.wipe_templates_keeping_xpack()?;
        } else {
            if self.features.legacy_templates() {
                let r = self.req("DELETE", "/_template/*", None)?;
                if unsupported(&r) {
                    self.skipped_steps += 1;
                } else if r.status >= 300 {
                    return Err(Self::fail("delete legacy templates", &r));
                }
            }
            // a failure of either of these two is ignored by ES
            let _ = self.req("DELETE", "/_index_template/*", None)?;
            let _ = self.req("DELETE", "/_component_template/*", None)?;
        }
        self.wipe_cluster_settings()?;
        self.delete_all_node_shutdown_metadata()
    }

    fn get_body(&self, path: &str) -> Result<Option<Value>, String> {
        let r = self.req("GET", path, None)?;
        if r.status >= 300 {
            return Ok(None);
        }
        Ok(r.body.as_deref().and_then(|b| parse_json(&String::from_utf8_lossy(b)).ok()))
    }

    fn names_of(v: Option<Value>, key: &str) -> Vec<String> {
        match v.and_then(|v| v.get(key).cloned()) {
            Some(Value::List(l)) => l.iter().filter_map(|t| t.get("name").and_then(Value::as_str).map(str::to_string)).collect(),
            _ => Vec::new(),
        }
    }

    /// wipeCluster with x-pack: delete only the templates x-pack does not
    /// recreate; ES logs and ignores every failure here except reading the
    /// legacy templates.
    fn wipe_templates_keeping_xpack(&mut self) -> Result<(), String> {
        for (list, key, delete) in [
            ("/_index_template", "index_templates", "/_index_template/"),
            ("/_component_template", "component_templates", "/_component_template/"),
        ] {
            let names: Vec<String> = Self::names_of(self.get_body(list)?, key).into_iter().filter(|n| !is_xpack_template(n)).collect();
            if !names.is_empty() {
                let _ = self.req("DELETE", &format!("{delete}{}", names.join(",")), None)?;
            }
        }
        if self.features.legacy_templates() {
            let r = self.req("GET", "/_template", None)?;
            if r.status >= 300 {
                return Err(Self::fail("get legacy templates", &r));
            }
            if let Some(Value::Map(t)) = r.body.as_deref().and_then(|b| parse_json(&String::from_utf8_lossy(b)).ok()) {
                for (name, _) in t.iter().filter(|(n, _)| !is_xpack_template(n)) {
                    let _ = self.req("DELETE", &format!("/_template/{name}"), None)?;
                }
            }
        }
        Ok(())
    }

    fn delete_all_node_shutdown_metadata(&mut self) -> Result<(), String> {
        if !self.features.shutdown {
            return Ok(());
        }
        let r = self.req("GET", "/_nodes/shutdown", None)?;
        if r.status >= 300 {
            return Err(Self::fail("deleteAllNodeShutdownMetadata", &r));
        }
        let nodes = r.body.as_deref().and_then(|b| parse_json(&String::from_utf8_lossy(b)).ok()).and_then(|v| v.get("nodes").cloned());
        if let Some(Value::List(nodes)) = nodes {
            for n in nodes {
                if let Some(id) = n.get("node_id").and_then(Value::as_str) {
                    let d = self.req("DELETE", &format!("/_nodes/{id}/shutdown"), None)?;
                    if d.status >= 300 {
                        return Err(Self::fail("deleteAllNodeShutdownMetadata", &d));
                    }
                }
            }
        }
        Ok(())
    }

    fn wipe_snapshots(&mut self) -> Result<(), String> {
        let r = self.req("GET", "/_snapshot/_all", None)?;
        if unsupported(&r) {
            self.skipped_steps += 1;
            return Ok(());
        }
        if r.status >= 300 {
            return Err(Self::fail("wipeSnapshots", &r));
        }
        let repos = r.body.as_deref().and_then(|b| parse_json(&String::from_utf8_lossy(b)).ok());
        if let Some(Value::Map(repos)) = repos {
            for (name, spec) in repos {
                if spec.get("type").and_then(Value::as_str) == Some("fs") {
                    let d = self.req("DELETE", &format!("/_snapshot/{name}/*"), None)?;
                    if d.status >= 300 {
                        return Err(Self::fail("wipeSnapshots", &d));
                    }
                }
                let d = self.req("DELETE", &format!("/_snapshot/{name}"), None)?;
                if d.status >= 300 {
                    return Err(Self::fail("deleteRepository", &d));
                }
            }
        }
        Ok(())
    }

    fn wipe_all_indices(&mut self) -> Result<(), String> {
        let patterns = ["*", "-.ds-ilm-history-*", "-.ds-.slm-history-*", "-.ds-.watcher-history-*", "-.ds-.triggered_watches-*"];
        let path = format!("/{}?expand_wildcards={}", patterns.join(","), form_encode("open,closed,hidden"));
        let r = self.req("DELETE", &path, None)?;
        if r.status == 404 {
            return Ok(());
        }
        if r.status >= 300 {
            return Err(Self::fail("wipeAllIndices", &r));
        }
        let ack = r.body.as_deref().and_then(|b| parse_json(&String::from_utf8_lossy(b)).ok()).and_then(|v| v.get("acknowledged").cloned());
        if !matches!(ack, Some(Value::Bool(true))) {
            return Err("cleanup [wipeAllIndices]: not acknowledged".into());
        }
        Ok(())
    }

    fn wipe_cluster_settings(&mut self) -> Result<(), String> {
        let r = self.req("GET", "/_cluster/settings", None)?;
        if unsupported(&r) {
            self.skipped_steps += 1;
            return Ok(());
        }
        if r.status >= 300 {
            return Err(Self::fail("wipeClusterSettings", &r));
        }
        let Some(Value::Map(types)) = r.body.as_deref().and_then(|b| parse_json(&String::from_utf8_lossy(b)).ok()) else {
            return Ok(());
        };
        let mut body = String::from("{");
        let mut must_clear = false;
        for (t, settings) in &types {
            let Value::Map(s) = settings else { continue };
            if s.is_empty() {
                continue;
            }
            if must_clear {
                body.push(',');
            }
            must_clear = true;
            body.push_str(&format!("\"{t}\":{{"));
            body.push_str(&s.iter().map(|(k, _)| format!("\"{k}.*\":null")).collect::<Vec<_>>().join(","));
            body.push('}');
        }
        body.push('}');
        if must_clear {
            let p = self.req("PUT", "/_cluster/settings", Some(&body))?;
            if p.status >= 300 {
                return Err(Self::fail("wipeClusterSettings", &p));
            }
        }
        Ok(())
    }

    /// waitForClusterStateUpdatesToFinish: pending tasks drain (assertBusy).
    fn wait_for_pending_tasks(&mut self) -> Result<(), String> {
        let start = Instant::now();
        loop {
            let r = self.req("GET", "/_cluster/pending_tasks", None)?;
            if unsupported(&r) {
                self.skipped_steps += 1;
                return Ok(());
            }
            if r.status >= 300 {
                return Err(Self::fail("waitForClusterStateUpdatesToFinish", &r));
            }
            let empty = r
                .body
                .as_deref()
                .and_then(|b| parse_json(&String::from_utf8_lossy(b)).ok())
                .and_then(|v| v.get("tasks").cloned())
                .is_none_or(|t| matches!(t, Value::List(ref l) if l.is_empty()));
            if empty {
                return Ok(());
            }
            if start.elapsed() > Duration::from_secs(30) {
                return Err("cleanup: pending cluster tasks did not drain".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xpack_templates_are_kept() {
        for t in [".monitoring-es-mb", "logs", "metrics-apm.app@template", "ilm-history-7", ".kibana-reporting", "profiling-events-otel@template", ".watch-history-18", "elastic-connectors-sync-jobs"] {
            assert!(is_xpack_template(t), "{t}");
        }
        for t in ["my-template1", "test-ds-template", "v2_template", "logs@custom", "global", "logsdb"] {
            assert!(!is_xpack_template(t), "{t}");
        }
    }

    #[test]
    fn product_features_follow_module_names() {
        let f = ProductFeatures::from_modules(["analysis-common", "x-pack-core", "x-pack-ilm", "x-pack-shutdown"]);
        assert!(f.xpack && f.ilm_slm && f.shutdown && !f.ccr);
        assert_eq!(f.unported(), vec!["deleteAllSLMPolicies", "deleteAllILMPolicies"]);
        let plain = ProductFeatures::from_modules(["data-streams", "searchable-snapshots-not"]);
        assert_eq!(plain, ProductFeatures::default());
        let serverless = ProductFeatures::from_modules(["x-pack-ilm", "serverless-core"]);
        assert!(serverless.xpack && !serverless.ilm_slm && !serverless.legacy_templates());
    }
}
