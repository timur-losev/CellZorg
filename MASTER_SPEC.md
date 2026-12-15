# MASTER_SPEC — Elasticsearch-compatible search engine in Rust

Status: draft v0.1 (2026-12-15). This is the root specification; every other
document (ARCHITECTURE.md, FEATURE_MATRIX.yaml, future COMPATIBILITY.md,
TESTING.md, …) elaborates a section of this file and must not contradict it.

## 1. Mission

A from-source reimplementation of Elasticsearch in Rust that existing
infrastructure cannot tell apart from the original — same REST API, same
query semantics, same index files on disk, same inter-node protocol — with
substantially lower resource consumption and no JVM.

The success criterion is not lines ported. It is: **an operator can remove
the original Elasticsearch from their infrastructure, node by node, without
applications, users, or Kibana noticing anything except improved performance.**

## 2. Reference version

- Compatibility target: **Elasticsearch 9.6.0** (released December 2026),
  including the 8.x REST compatibility mode it provides.
- Bundled Lucene: **10.5.2** (pinned in `build-tools-internal/version.properties`;
  confirmed by `IndexVersions.UPGRADE_TO_LUCENE_10_5_2`). Default on-disk codec
  is ES's own **"Elasticsearch96"** (SPI name), wrapping `Lucene104Codec` with
  Elasticsearch-custom formats — see ARCHITECTURE §3.1.
- The target is pinned. Support for later ES releases is a repeatable,
  largely automated process (see tools/gen_feature_matrix.py and TESTING.md),
  never a moving target during development.
- Local reference sources: `sources/elasticsearch-9.6.0/` and the OpenSearch
  3.10.1 mirror (core + 12 plugins, synchronized tag 3.10.1.0). See the
  `sources:` section of FEATURE_MATRIX.yaml for the authoritative list.

## 3. Compatibility contract

Each row is a hard requirement in Compatibility Mode unless marked otherwise.

| Layer | Requirement |
|---|---|
| REST API | All endpoints, parameters, response bodies, HTTP codes, error formats of ES 9.6.0 (+8.x compat headers) |
| Query DSL | All query types with identical semantics |
| Relevance | Equivalent ranking/scoring (BM25 and friends); differential-tested |
| Aggregations | All aggregations incl. pipeline; analytics aggs reimplemented (clean-room) |
| Client SDKs | Official Elastic clients work unmodified |
| Kibana | Original (triple-licensed) Kibana runs unpatched against this engine |
| Logstash / Beats / Agent | Full ingestion compatibility; Fleet APIs implemented |
| Configuration | elasticsearch.yml, env vars, CLI flags, keystore |
| Security | AuthN/AuthZ feature parity: realms, RBAC, API keys, TLS, DLS/FLS |
| Monitoring | All stats/info APIs; honest native metrics inside JVM-shaped response structures |
| Snapshots | Restore original ES snapshots; create snapshots ES can restore (Compatibility Mode) |
| Storage | Read AND write Lucene 10.x index format (N-2 read support via backward codecs) |
| Transport | Elasticsearch binary inter-node protocol, version-negotiated |
| Mixed clusters | Java and Rust nodes coexist in one cluster |
| Rolling upgrade | Replace Java nodes with Rust nodes with zero downtime and reversibility |
| Plugins | Plugin API surface compatibility is a goal; running Java plugin binaries is NOT in scope |
| ES\|QL, SQL, EQL | Implemented (clean-room / OpenSearch-derived); ES|QL is a separate milestone |

Explicitly **out of scope** (FEATURE_MATRIX `out-of-scope`): Machine Learning
(anomaly detection, ml-cpp, proprietary ELSER weights), Enterprise Search
backend, Universal Profiling backend, GPU vector indexing, Elastic serverless
("stateless") internals. Out-of-scope APIs must return honest, documented
errors — never stubs that fake success.

## 4. Operating modes

| | Compatibility Mode (default) | Native Mode |
|---|---|---|
| REST API | Elasticsearch | Elasticsearch |
| Index format | Lucene (bit-compatible) | Native (Tantivy-derived, optimized) |
| Java nodes in cluster | Yes | No |
| Original snapshots | Yes | Via export/import |
| Rollback to Java ES | Supported | Via migration |
| Storage optimization | Bounded by Lucene format | Unbounded |

Native Mode is an optimization for all-Rust clusters and ships after
Compatibility Mode works. No feature may exist in Native Mode only.

## 5. Licensing and provenance (binding policy)

- Project license: **AGPL-3.0-only**. Sources stay open; no paid tiers,
  no license checks, no feature gates.
- Source policy per component is machine-readable in **FEATURE_MATRIX.yaml**
  (177 components). Strategies:
  - `direct-port-agpl` — ES core (server/, modules/, libs/, plugins/;
    triple-licensed, AGPL elected). ~11.9k files incl. cluster coordination,
    transport protocol, Painless.
  - `port-from-opensearch` — Apache-2.0 analogs for ELv2 features
    (security, ILM, CCR, SQL, inference, async-search, spatial, …).
  - `direct-port-apache` — Lucene and vendored Apache code.
  - `clean-room` — ELv2-only features with no OSS analog (ES|QL, EQL, KQL,
    analytics aggs, BBQ, logsdb remainder, …): implemented from documentation,
    elasticsearch-specification, and black-box behavior. **Implementing agents
    never read ELv2 sources.** ELv2 code is research-side input for behavioral
    specs only.
  - `out-of-scope` — see §3.
- Every ported file carries a provenance header: origin repo, version/commit,
  path, license, method. Automated license gate runs in CI (deny by default).
- Independent brand required; no "Elastic"/"Elasticsearch" in the product
  name. The `X-Elastic-Product` response header question requires legal
  review before GA (technical interop vs. misrepresentation).

## 6. Performance targets (engineering goals, not marketing claims)

Measured separately per mode, same replication/durability/load/hardware,
against ES 9.6.0 via Rally tracks. Preliminary until first benchmark run.

| Metric | ES 9.6.0 | Target |
|---|---|---|
| RAM at equal load | 100% | ≤ 40% |
| CPU at equal throughput | 100% | ≤ 60% |
| Search latency p50 / p99 | 100% | ≤ 70% / ≤ 50% |
| Indexing / search throughput | 1× | ≥ 2× |
| Cold start | 100% | ≤ 15% |
| Index size (Native Mode) | 100% | ≤ 80% |
| Acknowledged-write loss | 0 | 0 (non-negotiable) |

## 7. Primary acceptance test

A 3-node ES 9.6.0 cluster under continuous read/write load is converted
node-by-node to Rust nodes, then (reverse direction) back to Java nodes:

1. [Java, Java, Java] → replace node 1 → [Rust, Java, Java]
2. → [Rust, Rust, Java] → [Rust, Rust, Rust]
3. Reverse migration back to Java at any step.

Pass criteria: zero service interruption, zero data loss, zero client-side
changes, green cluster health at every step, Kibana functional throughout.
This test is automated and is the definition of "done" for Compatibility Mode.

## 8. Quality gates (every PR / agent batch)

1. License gate: no ELv2/unknown-provenance code (automated header scan).
2. Differential tests: response parity vs. live ES 9.6.0 for touched APIs.
3. Elasticsearch's own REST test suites (AGPL-portable YAML tests) pass.
4. No silent parameter drops: unsupported input → explicit error.
5. No fake-success stubs anywhere, including out-of-scope APIs.

## 9. Milestones (dependency order, not dates)

- **M0 Foundation**: Lucene codec layer in Rust (read/write 10.x segments),
  Tantivy integration/extension decision per ARCHITECTURE §4, storage
  abstractions, elasticsearch.yml config parsing.
- **M1 Single node**: REST layer + Query DSL + core aggregations + mappings
  over Lucene-format indices; official SDK smoke tests green; Painless VM.
- **M2 Cluster**: binary transport protocol, cluster coordination
  (ES algorithm, not generic Raft), replication, recovery, snapshots.
- **M3 Mixed cluster**: joins a live Java 9.6.0 cluster; §7 acceptance test.
- **M4 Platform features**: security, ILM/SLM, CCR, async-search, SQL,
  inference (from OpenSearch ports); Kibana unpatched; monitoring APIs.
- **M5 ES|QL**: clean-room language implementation (consider DataFusion).
- **M6 Native Mode**: Tantivy-native codec, migration tooling, benchmarks.

ES|QL is deliberately isolated: the ecosystem (Kibana, SDKs, Logstash)
functions without it, and it is the largest clean-room item (~7.3k files of
reference behavior).

## 10. Open questions

- Product name / brand (trademark screening pending).
- `X-Elastic-Product` header stance (legal).
- Patent review for vector quantization (BBQ) and TSDB downsampling.
- Freedom-to-operate analysis before any public release.

Resolved:
- ~~Which Lucene version ships inside ES 9.6.0~~ → **Lucene 10.5.2**, default
  codec `Elasticsearch96` (see §2); resolved 2026-12-15 from sources.
