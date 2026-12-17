// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   test/yaml-rest-runner/src/main/java/org/elasticsearch/test/rest/yaml/ESClientYamlSuiteTestCase.java (test)
//   test/framework/src/main/java/org/elasticsearch/test/rest/ESRestTestCase.java
//     (initClient: node versions, modules, getClusterStateFeatures)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// L1 conformance runner (TESTING.md section 3): runs ES's YAML REST test
// suites, unmodified, against one node and reports per test. Prerequisites
// (cluster features, capabilities) are evaluated against a reference node
// when one is given, so that the tests counted are those ES 9.6.0 itself
// runs; requests go to the target.
//
// Usage:
//   yaml-rest-runner --target HOST:PORT [--reference HOST:PORT] [--tests DIR]
//       [--spec DIR] [--filter TEXT]... [--seed N] [--relax D-0003]
//       [--xpack] [--report FILE] [--verbose] [--parse-only]

mod cleanup;
mod exec;
mod http;
mod spec;
mod suite;
mod value;
mod yaml;

use exec::{evaluate_prereq, run_sections, ClusterInfo, Context, Outcome, Rng, Stash};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use value::{parse_json, Value};

const DEFAULT_TESTS: &str = "sources/elasticsearch-9.6.0/rest-api-spec/src/yamlRestTest/resources/rest-api-spec/test";
const DEFAULT_SPEC: &str = "sources/elasticsearch-9.6.0/rest-api-spec/src/main/resources/rest-api-spec/api";

struct Args {
    target: String,
    reference: Option<String>,
    tests: PathBuf,
    spec: PathBuf,
    filters: Vec<String>,
    seed: u64,
    relax: HashSet<String>,
    xpack: bool,
    report: Option<PathBuf>,
    verbose: bool,
    parse_only: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        target: String::new(),
        reference: None,
        tests: PathBuf::from(DEFAULT_TESTS),
        spec: PathBuf::from(DEFAULT_SPEC),
        filters: Vec::new(),
        seed: 0,
        relax: HashSet::new(),
        xpack: false,
        report: None,
        verbose: false,
        parse_only: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut val = || it.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--target" => a.target = val()?,
            "--reference" => a.reference = Some(val()?),
            "--tests" => a.tests = PathBuf::from(val()?),
            "--spec" => a.spec = PathBuf::from(val()?),
            "--filter" => a.filters.push(val()?),
            "--seed" => a.seed = val()?.parse().map_err(|_| "--seed needs a number")?,
            "--relax" => {
                let id = val()?;
                if id != "D-0003" {
                    return Err(format!("--relax accepts DIVERGENCES ids with a runner relaxation (D-0003), not [{id}]"));
                }
                a.relax.insert(id);
            }
            "--xpack" => a.xpack = true,
            "--report" => a.report = Some(PathBuf::from(val()?)),
            "--verbose" => a.verbose = true,
            "--parse-only" => a.parse_only = true,
            other => return Err(format!("unknown argument [{other}]")),
        }
    }
    if a.target.is_empty() && !a.parse_only {
        return Err("--target HOST:PORT is required".into());
    }
    Ok(a)
}

fn get_json(host: &str, path: &str) -> Result<Value, String> {
    let r = http::request(host, "GET", path, &[], None)?;
    let body = r.body.as_deref().map(String::from_utf8_lossy).unwrap_or_default().to_string();
    if r.status >= 300 {
        return Err(format!("GET {path} on {host}: [{}] {body}", r.status));
    }
    parse_json(&body)
}

/// ESRestTestCase.initClient: node versions and modules from _nodes/plugins,
/// node features from the cluster state.
fn cluster_info(host: &str, xpack: bool) -> Result<ClusterInfo, String> {
    let nodes = get_json(host, "/_nodes/plugins")?;
    let mut versions = Vec::new();
    if let Some(Value::Map(ns)) = nodes.get("nodes") {
        for (_, n) in ns {
            if let Some(v) = n.get("version") {
                versions.push(v.java_string());
            }
        }
    }
    let state = get_json(host, "/_cluster/state?filter_path=nodes_features")?;
    let mut node_features = Vec::new();
    if let Some(Value::List(nf)) = state.get("nodes_features") {
        for n in nf {
            let set: HashSet<String> = match n.get("features") {
                Some(Value::List(fs)) => fs.iter().filter_map(|f| f.as_str().map(str::to_string)).collect(),
                _ => HashSet::new(),
            };
            node_features.push(set);
        }
    }
    Ok(ClusterInfo { versions, node_features, has_xpack: xpack, os: String::new(), capabilities_host: host.to_string() })
}

/// ESRestTestCase.initClient: product features from every node's modules.
/// A node that does not implement nodes info (TESTING.md section 3 subset
/// rule) runs no x-pack module.
fn target_features(host: &str) -> Result<cleanup::ProductFeatures, String> {
    let r = http::request(host, "GET", "/_nodes/plugins", &[], None)?;
    if cleanup::unsupported(&r) {
        return Ok(cleanup::ProductFeatures::default());
    }
    let body = r.body.as_deref().map(String::from_utf8_lossy).unwrap_or_default().to_string();
    if r.status >= 300 {
        return Err(format!("GET /_nodes/plugins on {host}: [{}] {body}", r.status));
    }
    let nodes = parse_json(&body)?;
    let mut names = Vec::new();
    if let Some(Value::Map(ns)) = nodes.get("nodes") {
        for (_, n) in ns {
            if let Some(Value::List(ms)) = n.get("modules") {
                names.extend(ms.iter().filter_map(|m| m.get("name").and_then(Value::as_str).map(str::to_string)));
            }
        }
    }
    Ok(cleanup::ProductFeatures::from_modules(names.iter().map(String::as_str)))
}

fn find_suites(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "yml" || x == "yaml") {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

#[derive(Default)]
struct Tally {
    passed: usize,
    failed: usize,
    skipped: usize,
}

fn seed_for(seed: u64, path: &str) -> u64 {
    path.bytes().fold(seed ^ 0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

fn json_str(s: &str) -> String {
    let mut out = String::new();
    value::write_json(&Value::Str(s.to_string()), &mut out);
    out
}

fn main() {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let spec = match spec::RestSpec::load(&args.spec) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("rest spec: {e}");
            std::process::exit(2);
        }
    };
    if args.parse_only {
        let (mut ok, mut tests, mut bad) = (0, 0, 0);
        for file in find_suites(&args.tests) {
            match suite::parse_suite(&args.tests, &file) {
                Ok(s) => {
                    ok += 1;
                    tests += s.tests.len();
                }
                Err(e) => {
                    bad += 1;
                    println!("PARSE ERROR {}: {e}", file.display());
                }
            }
        }
        println!("{ok} suites parsed ({tests} tests), {bad} failed");
        return;
    }
    let info_host = args.reference.clone().unwrap_or_else(|| args.target.clone());
    let info = match cluster_info(&info_host, args.xpack) {
        Ok(i) => i,
        Err(e) => {
            eprintln!("cannot read node versions and features from {info_host}: {e}\n(pass --reference HOST:PORT of an Elasticsearch 9.6.0 node)");
            std::process::exit(2);
        }
    };
    let node_version = get_json(&args.target, "/")
        .ok()
        .and_then(|v| v.get("version").and_then(|v| v.get("number")).map(Value::java_string))
        .unwrap_or_default();
    // the cleanup goes by what the target itself runs (initClient)
    let features = match target_features(&args.target) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("cannot read the modules of {}: {e}", args.target);
            std::process::exit(2);
        }
    };
    let unported = features.unported();
    if !unported.is_empty() {
        eprintln!("note: the target runs features whose cleanup this runner does not port: {}", unported.join(", "));
    }
    // one JSON line per suite parse error and per test, written as each
    // finishes (a long run can be followed, and survives an interruption)
    let mut report = match &args.report {
        Some(p) => match std::fs::File::create(p) {
            Ok(f) => Some((p.clone(), f)),
            Err(e) => {
                eprintln!("report {}: {e}", p.display());
                std::process::exit(2);
            }
        },
        None => None,
    };
    let mut emit = |line: String| {
        if let Some((p, f)) = &mut report {
            use std::io::Write;
            if let Err(e) = f.write_all(line.as_bytes()).and_then(|_| f.flush()) {
                eprintln!("report {}: {e}", p.display());
                std::process::exit(2);
            }
        }
    };
    let mut by_api: BTreeMap<String, Tally> = BTreeMap::new();
    let mut total = Tally::default();
    let mut parse_errors = 0;
    let mut relaxed = 0;
    let mut cleanup_skips = 0;
    for file in find_suites(&args.tests) {
        let rel = file.strip_prefix(&args.tests).unwrap_or(&file).to_string_lossy().replace('\\', "/");
        if !args.filters.is_empty() && !args.filters.iter().any(|f| rel.contains(f.as_str())) {
            continue;
        }
        let api_dir = rel.split('/').next().unwrap_or_default().to_string();
        let suite = match suite::parse_suite(&args.tests, &file) {
            Ok(s) => s,
            Err(e) => {
                parse_errors += 1;
                println!("PARSE ERROR {rel}: {e}");
                emit(format!("{{\"suite\":{},\"status\":\"parse_error\",\"messages\":[{}]}}\n", json_str(&rel), json_str(&e)));
                continue;
            }
        };
        for test in &suite.tests {
            let test_path = format!("{}/{}", suite.path, test.name);
            let tally = by_api.entry(api_dir.clone()).or_default();
            let mut errors: Vec<String> = Vec::new();
            // prerequisites: the setup's and teardown's skip the whole suite
            let mut outcome = Outcome::Run;
            for (p, desc) in [(&suite.setup.prereq, &suite.path), (&suite.teardown.prereq, &suite.path), (&test.prereq, &test_path)] {
                match evaluate_prereq(p, &info, &spec, desc) {
                    Ok(Outcome::Run) => {}
                    Ok(skip) => {
                        outcome = skip;
                        break;
                    }
                    Err(e) => {
                        errors.push(format!("prerequisite: {e}"));
                        break;
                    }
                }
            }
            if let Outcome::Skip(reason) = &outcome {
                tally.skipped += 1;
                total.skipped += 1;
                if args.verbose {
                    println!("SKIP {test_path}: {reason}");
                }
                emit(format!("{{\"test\":{},\"status\":\"skip\",\"messages\":[{}]}}\n", json_str(&test_path), json_str(reason)));
                continue;
            }
            if errors.is_empty() && test.sections.is_empty() {
                errors.push(format!("No executable sections loaded for [{test_path}]"));
            }
            let mut ctx = Context {
                spec: &spec,
                host: args.target.clone(),
                stash: Stash::default(),
                response: None,
                rng: Rng::new(seed_for(args.seed, &test_path)),
                node_version: node_version.clone(),
                relax_product_header: args.relax.contains("D-0003"),
                product_header_relaxed: 0,
            };
            if errors.is_empty() {
                run_sections(&mut ctx, &suite.path, &suite.setup.sections, &mut errors);
                ctx.clear();
                ctx.stash.stash_value("_project_id_prefix_", Value::Str(String::new()));
                run_sections(&mut ctx, &suite.path, &test.sections, &mut errors);
                run_sections(&mut ctx, &suite.path, &suite.teardown.sections, &mut errors);
            }
            relaxed += ctx.product_header_relaxed;
            let mut c = cleanup::Cleanup { host: &args.target, features, skipped_steps: 0 };
            if let Err(e) = c.run() {
                errors.push(e);
            }
            cleanup_skips += c.skipped_steps;
            let status = if errors.is_empty() { "pass" } else { "fail" };
            if errors.is_empty() {
                tally.passed += 1;
                total.passed += 1;
                if args.verbose {
                    println!("PASS {test_path}");
                }
            } else {
                tally.failed += 1;
                total.failed += 1;
                if args.verbose {
                    println!("FAIL {test_path}\n    {}", errors.join("\n    ").chars().take(2000).collect::<String>());
                }
            }
            emit(format!(
                "{{\"test\":{},\"status\":\"{status}\",\"messages\":[{}]}}\n",
                json_str(&test_path),
                errors.iter().map(|e| json_str(e)).collect::<Vec<_>>().join(",")
            ));
        }
    }
    for (api, t) in &by_api {
        let run = t.passed + t.failed;
        println!("{api}: {}/{run} passed ({} skipped)", t.passed, t.skipped);
    }
    let run = total.passed + total.failed;
    let pct = if run == 0 { 0.0 } else { 100.0 * total.passed as f64 / run as f64 };
    println!(
        "TOTAL: {}/{run} passed ({pct:.1}%), {} skipped by prerequisites, {parse_errors} suites failed to parse",
        total.passed, total.skipped
    );
    if relaxed > 0 {
        println!("D-0003 relaxed: {relaxed} responses without X-elastic-product");
    }
    if cleanup_skips > 0 {
        println!("cleanup steps skipped as unsupported by the node: {cleanup_skips}");
    }
}
