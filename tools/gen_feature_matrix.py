# SPDX-License-Identifier: AGPL-3.0-only
"""Generate FEATURE_MATRIX.yaml from the local source mirror in sources/.

Walks elasticsearch-<ver>/ (server, libs, modules, plugins, x-pack/plugin),
classifies every source file by its license header, and merges a curated
strategy map (x-pack module -> replacement source). Rerun after bumping the
reference Elasticsearch version or the OpenSearch mirrors.

Usage: python -I tools/gen_feature_matrix.py [sources_dir] [out_file]
"""
import os
import sys
import collections

SOURCES = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(__file__), "..", "sources")
OUT = sys.argv[2] if len(sys.argv) > 2 else os.path.join(os.path.dirname(__file__), "..", "FEATURE_MATRIX.yaml")
ES_DIR = "elasticsearch-9.6.0"
ES_VERSION = "9.6.0"

EXTS = {".java", ".kt", ".groovy", ".ts", ".js", ".py", ".g4", ".st"}


def classify(path):
    try:
        with open(path, "r", encoding="utf-8", errors="ignore") as f:
            head = f.read(2048)
    except OSError:
        return "unreadable"
    if "GNU Affero General Public License v3.0 only" in head or "Server Side Public License" in head:
        return "triple"
    if "Elastic License" in head:
        return "elv2-only"
    if "Apache License" in head or "Apache-2.0" in head:
        return "apache"
    return "no-header"


def count_dir(root):
    c = collections.Counter()
    for dirpath, _dirnames, filenames in os.walk(root):
        for fn in filenames:
            if os.path.splitext(fn)[1] in EXTS:
                c[classify(os.path.join(dirpath, fn))] += 1
    return c


# Verified local mirrors (license checked per-file on 2026-12-15).
SOURCE_REPOS = [
    ("elasticsearch", "elastic/elasticsearch", "v9.6.0", "AGPL-3.0-only (chosen from triple) outside x-pack; x-pack is ELv2-only", ES_DIR),
    ("opensearch", "opensearch-project/OpenSearch", "3.10.1", "Apache-2.0", "OpenSearch-3.10.1"),
    ("opensearch-security", "opensearch-project/security", "3.10.1.0", "Apache-2.0", "security-3.10.1.0"),
    ("opensearch-index-management", "opensearch-project/index-management", "3.10.1.0", "Apache-2.0", "index-management-3.10.1.0"),
    ("opensearch-ccr", "opensearch-project/cross-cluster-replication", "3.10.1.0", "Apache-2.0", "cross-cluster-replication-3.10.1.0"),
    ("opensearch-alerting", "opensearch-project/alerting", "3.10.1.0", "Apache-2.0", "alerting-3.10.1.0"),
    ("opensearch-sql", "opensearch-project/sql", "3.10.1.0", "Apache-2.0", "sql-3.10.1.0"),
    ("opensearch-neural-search", "opensearch-project/neural-search", "3.10.1.0", "Apache-2.0", "neural-search-3.10.1.0"),
    ("opensearch-knn", "opensearch-project/k-NN", "3.10.1.0", "Apache-2.0", "k-NN-3.10.1.0"),
    ("opensearch-ml-commons", "opensearch-project/ml-commons", "3.10.1.0", "Apache-2.0", "ml-commons-3.10.1.0"),
    ("opensearch-job-scheduler", "opensearch-project/job-scheduler", "3.10.1.0", "Apache-2.0", "job-scheduler-3.10.1.0"),
    ("opensearch-common-utils", "opensearch-project/common-utils", "3.10.1.0", "Apache-2.0", "common-utils-3.10.1.0"),
    ("opensearch-geospatial", "opensearch-project/geospatial", "3.10.1.0", "Apache-2.0", "geospatial-3.10.1.0"),
    ("opensearch-asynchronous-search", "opensearch-project/asynchronous-search", "3.10.1.0", "Apache-2.0", "asynchronous-search-3.10.1.0"),
    ("lucene", "apache/lucene", "match ES 9.6.0 Lucene version", "Apache-2.0", None),
    ("tantivy", "quickwit-oss/tantivy", "0.26.1+", "MIT", None),
    ("quickwit", "quickwit-oss/quickwit", "v0.9.3", "Apache-2.0", None),
    ("es-specification", "elastic/elasticsearch-specification", "main", "Apache-2.0", None),
    ("rally", "elastic/rally", "master", "Apache-2.0", None),
]

# Curated strategy for x-pack modules. Default for unlisted: clean-room, low.
# strategy: direct-port-agpl | direct-port-apache | port-from-opensearch | clean-room | out-of-scope | mixed
X = {
    "core":            ("clean-room", None, "high", "Shared x-pack framework (licensing, feature registration, common types). Mostly dissolves into native architecture; port infra patterns from opensearch-common-utils/job-scheduler."),
    "esql":            ("clean-room", "es-specification", "high", "No OSS analog (OpenSearch has PPL, not ES|QL). Largest clean-room item. Spec from docs, elasticsearch-specification and black-box differential tests. Consider DataFusion as execution engine."),
    "esql-core":       ("clean-room", "es-specification", "high", "See esql."),
    "ql":              ("clean-room", None, "high", "Shared query-language infra for esql/eql/sql. See esql."),
    "eql":             ("clean-room", None, "medium", "Event Query Language. No OSS analog."),
    "kql":             ("clean-room", None, "medium", "KQL parser. Small grammar; Kibana (triple-licensed repo) has a reference KQL grammar."),
    "sql":             ("port-from-opensearch", "opensearch-sql", "medium", "OpenSearch SQL diverged dialect; response formats must be reconciled with ES SQL via differential tests."),
    "security":        ("port-from-opensearch", "opensearch-security", "core", "RBAC, realms, API keys, TLS, DLS/FLS. Wire/REST compatibility with ES security APIs is clean-room on top."),
    "identity-provider": ("port-from-opensearch", "opensearch-security", "low", "SAML IdP. OpenSearch security covers SAML/OIDC as SP; IdP role is niche."),
    "ilm":             ("port-from-opensearch", "opensearch-index-management", "high", "OpenSearch ISM policies differ from ILM REST surface; API layer clean-room."),
    "slm":             ("port-from-opensearch", "opensearch-index-management", "medium", "Snapshot management exists in index-management."),
    "ccr":             ("port-from-opensearch", "opensearch-ccr", "medium", "Cross-cluster replication."),
    "watcher":         ("port-from-opensearch", "opensearch-alerting", "medium", "Alerting model differs from Watcher; Watcher REST/semantics clean-room on top. Also see opensearch-project/notifications (not yet mirrored)."),
    "inference":       ("port-from-opensearch", "opensearch-neural-search", "high", "Inference API, embeddings, rerankers. ml-commons provides model-serving infra. ELSER weights are proprietary - use open models; results will differ."),
    "ml":              ("out-of-scope", None, "none", "User decision 2026-12-15: ML (anomaly detection etc.) not needed. Stats-compatible stub APIs must still return honest errors, not fake success."),
    "ml-package-loader": ("out-of-scope", None, "none", "See ml."),
    "monitoring":      ("clean-room", None, "medium", "Stats collection/shipping. Most stats APIs live in server (AGPL-portable); this is the xpack collector/exporter."),
    "searchable-snapshots": ("port-from-opensearch", "opensearch", "medium", "OpenSearch core has searchable snapshots + remote store."),
    "frozen-indices":  ("clean-room", None, "low", "Legacy frozen tier; mostly superseded by searchable snapshots."),
    "snapshot-based-recoveries": ("port-from-opensearch", "opensearch", "medium", "Recovery from snapshot; OpenSearch remote-store recovery is the analog."),
    "rollup":          ("port-from-opensearch", "opensearch-index-management", "low", "Legacy rollup; index-management has rollup."),
    "downsample":      ("clean-room", None, "high", "TSDB downsampling; newer than OpenSearch rollup semantics. Needed for TSDB parity."),
    "transform":       ("port-from-opensearch", "opensearch-index-management", "medium", "Continuous transforms exist in index-management."),
    "analytics":       ("clean-room", None, "high", "Analytics aggs: boxplot, t_test, top_metrics, rate, string_stats, multi_terms, normalize... Pure algorithms, well documented; good first clean-room target."),
    "spatial":         ("port-from-opensearch", "opensearch-geospatial", "medium", "Plus Lucene spatial (Apache). geo_line/cartesian aggs may need clean-room."),
    "vector-tile":     ("clean-room", None, "low", "Mapbox vector tiles endpoint; Rust has mature MVT crates."),
    "rank-rrf":        ("clean-room", None, "medium", "RRF is a published algorithm (trivial); response plumbing clean-room."),
    "rank-vectors":    ("port-from-opensearch", "opensearch-knn", "medium", "Late-interaction vectors. Lucene (Apache) covers most vector infra."),
    "diskbbq":         ("clean-room", None, "high", "BBQ quantization - Elastic flagship. Check Lucene for upstreamed parts first; patent review required."),
    "gpu":             ("out-of-scope", None, "none", "GPU-accelerated vector indexing; revisit later."),
    "knn-eval":        ("clean-room", None, "low", "kNN recall evaluation API."),
    "graph":           ("clean-room", None, "low", "Graph exploration API. No OSS analog."),
    "enrich":          ("clean-room", None, "medium", "Enrich processor/policies. No OSS analog; algorithmically simple (lookup indices)."),
    "autoscaling":     ("clean-room", None, "low", "Autoscaling deciders API."),
    "logsdb":          ("clean-room", None, "high", "index.mode=logsdb, synthetic _source. Core synthetic-source bits in server are AGPL-portable; this is the ELv2 remainder."),
    "async":           ("port-from-opensearch", "opensearch-asynchronous-search", "medium", "Async search framework."),
    "async-search":    ("port-from-opensearch", "opensearch-asynchronous-search", "medium", "See async."),
    "old-lucene-versions": ("direct-port-apache", "lucene", "medium", "Mostly Apache-2.0 Lucene backward codecs (66 of 88 files) - direct port; needed to read N-2 indices."),
    "deprecation":     ("clean-room", None, "medium", "Deprecation info API."),
    "migrate":         ("clean-room", None, "medium", "Migration/reindex APIs for upgrades; needed for rolling-upgrade parity."),
    "shutdown":        ("clean-room", None, "high", "Node shutdown API; required for orderly rolling replacement of nodes."),
    "stack":           ("clean-room", None, "medium", "Built-in index/component templates (logs-*, metrics-*); data files, easy."),
    "apm-data":        ("clean-room", None, "low", "APM index templates/pipelines; mostly data files."),
    "otel-data":       ("clean-room", None, "medium", "OTel index templates; mostly data files."),
    "prometheus":      ("clean-room", None, "medium", "Prometheus metrics endpoint; natural fit for Rust prometheus crates."),
    "fleet":           ("clean-room", None, "medium", "Fleet internal APIs; required for Elastic Agent compatibility."),
    "logstash":        ("clean-room", None, "medium", "Logstash central management APIs."),
    "kibana":          ("clean-room", None, "core", "Kibana system-index/reporting plumbing; required for unpatched Kibana. Kibana repo itself is triple-licensed - usable as behavioral reference under AGPL."),
    "ent-search":      ("out-of-scope", None, "none", "Enterprise Search backend is being sunset by Elastic; revisit on demand."),
    "profiling":       ("out-of-scope", None, "none", "Universal Profiling needs its own agent ecosystem."),
    "geoip-enterprise-downloader": ("clean-room", None, "low", "MaxMind enterprise DB downloader; free geoip downloader is in modules/ (AGPL-portable)."),
    "redact":          ("clean-room", None, "low", "Redact ingest processor; small."),
    "encryption":      ("clean-room", None, "low", "Encryption utilities."),
    "secure-settings": ("clean-room", None, "low", ""),
    "repositories-metering-api": ("clean-room", None, "low", ""),
    "write-load-forecaster": ("clean-room", None, "low", ""),
    "voting-only-node": ("clean-room", None, "medium", "Voting-only master-eligible nodes; part of cluster-coordination parity."),
    "dlm-frozen-transition": ("clean-room", None, "low", ""),
    "wildcard":        ("clean-room", None, "medium", "wildcard field type; algorithm documented (ngram + automaton)."),
    "mapper-aggregate-metric": ("clean-room", None, "medium", "Field type; OpenSearch has an equivalent in core as reference."),
    "mapper-constant-keyword": ("clean-room", None, "medium", "Field type; OpenSearch core has constant_keyword."),
    "mapper-counted-keyword": ("clean-room", None, "low", "Field type."),
    "mapper-unsigned-long": ("clean-room", None, "medium", "Field type; OpenSearch core has unsigned_long."),
    "mapper-version":  ("clean-room", None, "low", "version field type."),
    "search-business-rules": ("clean-room", None, "low", "pinned query."),
    "stateless":       ("out-of-scope", None, "none", "Elastic serverless internals; not part of self-hosted compatibility contract."),
    "stateless-sigterm": ("out-of-scope", None, "none", "See stateless."),
    "stateless-health-shards-availability": ("out-of-scope", None, "none", "See stateless."),
    "stateless-no-wait-for-active-shards": ("out-of-scope", None, "none", "See stateless."),
    "stateless-master-failover": ("out-of-scope", None, "none", "See stateless."),
    "src":             ("clean-room", None, "low", "x-pack plugin shared build sources."),
    "esql-core-deps":  ("clean-room", None, "high", ""),
}
ESQL_DS_NOTE = "ES|QL external datasource (part of ES|QL clean-room scope); for formats (parquet/orc/csv/...) use existing Rust crates (arrow-rs, object_store)."


def esc(s):
    return s.replace('"', "'")


def existing_notes(path):
    """`notes:` is the hand-editable part of the matrix (status, explicit
    gaps, escalations): keep what the current file says per component."""
    notes = {}
    if not os.path.exists(path):
        return notes
    name = None
    with open(path, encoding="utf-8") as f:
        for line in f:
            if line.startswith("  - name: "):
                name = line[len("  - name: "):].strip()
            elif name and line.startswith('    notes: "') and line.rstrip().endswith('"'):
                notes[name] = line.rstrip()[len('    notes: "'):-1]
    return notes


def main():
    es_root = os.path.join(SOURCES, ES_DIR)
    components = []

    # AGPL-portable groups
    core_groups = [("server", "server", "core",
                    "Indexing, search, core aggregations, mappings (incl. dense_vector), cluster coordination, binary transport protocol, REST layer, snapshots, recovery, translog.")]
    for parent, prio, note in (("modules", "core", "Built-in modules; includes lang-painless (Painless compiler/runtime), ingest, data-streams, reindex, analysis."),
                               ("libs", "core", "Internal libraries."),
                               ("plugins", "medium", "Optional bundled plugins (analysis, discovery, repository backends).")):
        for name in sorted(os.listdir(os.path.join(es_root, parent))):
            p = os.path.join(es_root, parent, name)
            if os.path.isdir(p):
                core_groups.append((f"{parent}/{name}", f"{parent}/{name}", prio, note if name == "" else ""))

    for comp_name, rel, prio, note in core_groups:
        c = count_dir(os.path.join(es_root, rel))
        total = sum(c.values())
        if total == 0:
            continue
        lic = "AGPL-3.0-only (triple-license election)" if c["triple"] >= c["apache"] else "Apache-2.0 (vendored)"
        components.append(dict(name=comp_name.replace("/", "-"), es_path=rel, files=total,
                               files_elv2=c["elv2-only"], files_triple=c["triple"], files_apache=c["apache"],
                               es_license=lic, strategy="direct-port-agpl" if c["triple"] >= c["apache"] else "direct-port-apache",
                               source="elasticsearch", priority=prio, notes=note))

    # x-pack modules
    xp = os.path.join(es_root, "x-pack", "plugin")
    for name in sorted(os.listdir(xp)):
        p = os.path.join(xp, name)
        if not os.path.isdir(p):
            continue
        c = count_dir(p)
        total = sum(c.values())
        if total == 0:
            continue
        if name.startswith("esql-datasource-"):
            strategy, source, prio, note = "clean-room", None, "medium", ESQL_DS_NOTE
        else:
            strategy, source, prio, note = X.get(name, ("clean-room", None, "low", "TODO: review strategy."))
        components.append(dict(name=f"xpack-{name}", es_path=f"x-pack/plugin/{name}", files=total,
                               files_elv2=c["elv2-only"], files_triple=c["triple"], files_apache=c["apache"],
                               es_license="Elastic-License-2.0-only" if c["elv2-only"] > c["apache"] else "mixed (see per-file headers)",
                               strategy=strategy, source=source, priority=prio, notes=note))

    kept = existing_notes(OUT)
    for comp in components:
        if comp["name"] in kept:
            comp["notes"] = kept[comp["name"]]

    # emit YAML
    lines = []
    a = lines.append
    a("# FEATURE_MATRIX.yaml - machine-readable registry of every Elasticsearch component,")
    a("# its license, and the implementation strategy for the Rust port.")
    a("# Generated by tools/gen_feature_matrix.py from per-file license headers in sources/.")
    a("# Strategies:")
    a("#   direct-port-agpl     - port Java directly; source files triple-licensed, AGPL-3.0-only elected")
    a("#   direct-port-apache   - port directly under Apache-2.0 terms (keep notices)")
    a("#   port-from-opensearch - port the Apache-2.0 OpenSearch analog, then reconcile behavior with ES 9.6 via differential tests")
    a("#   clean-room           - independent implementation from docs/spec/black-box behavior; NEVER read ELv2 sources")
    a("#   out-of-scope         - deliberately not implemented (honest errors, no fake-success stubs)")
    a("")
    a("meta:")
    a(f"  reference_version: {ES_VERSION}")
    a("  project_license: AGPL-3.0-only")
    a("  generated: 2026-12-15")
    a("  rule: a file's header decides its license; this matrix aggregates per module")
    a("  agents_policy: implementing agents may read only sources whose strategy is not clean-room/out-of-scope;")
    a("    ELv2-only files are research-side input for behavioral specs ONLY, never for code generation")
    a("")
    a("sources:")
    for key, repo, ver, lic, local in SOURCE_REPOS:
        a(f"  {key}:")
        a(f"    repository: {repo}")
        a(f"    version: \"{ver}\"")
        a(f"    license: \"{lic}\"")
        if local:
            a(f"    local_path: sources/{local}")
    a("")
    a("components:")
    for comp in components:
        a(f"  - name: {comp['name']}")
        a(f"    es_path: {comp['es_path']}")
        a(f"    files: {comp['files']}")
        a(f"    license_breakdown: {{elv2_only: {comp['files_elv2']}, triple: {comp['files_triple']}, apache: {comp['files_apache']}}}")
        a(f"    es_license: \"{comp['es_license']}\"")
        a(f"    strategy: {comp['strategy']}")
        if comp.get("source"):
            a(f"    source: {comp['source']}")
        a(f"    priority: {comp['priority']}")
        if comp["notes"]:
            a(f"    notes: \"{esc(comp['notes'])}\"")
    a("")

    with open(OUT, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines))

    by = collections.Counter(c["strategy"] for c in components)
    files_by = collections.Counter()
    for c in components:
        files_by[c["strategy"]] += c["files"]
    print(f"wrote {OUT}: {len(components)} components")
    for s, n in by.most_common():
        print(f"  {s:22s} {n:3d} components, {files_by[s]:6d} files")


if __name__ == "__main__":
    main()
