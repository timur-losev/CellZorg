# COMPATIBILITY — the contract, precisely

Status: draft v0.1 (2026-12-15). Elaborates MASTER_SPEC §3. TESTING.md defines
how each clause is verified. FEATURE_MATRIX.yaml tracks per-component state.

## 1. Compatibility levels (terminology used everywhere else)

| Level | Meaning | Where required |
|---|---|---|
| **bit** | Byte-identical artifacts | Index files (codec level), snapshot repo layout, transport frames for a given TransportVersion |
| **wire** | Same protocol state machine; bytes may differ where the protocol allows | Transport handshakes, cluster-state publication |
| **semantic** | Same observable result for same input (normalized JSON equality, defined float tolerance) | REST responses, Query DSL, aggregations |
| **behavioral** | Same side effects and lifecycle (timings may differ) | ILM transitions, recovery, snapshots, task management |

"Compatible" without qualifier in any project doc means: the level listed for
that layer in the table of §2.

## 2. Layer contracts

### 2.1 REST API — semantic

- Endpoint inventory = `sources/elasticsearch-9.6.0/rest-api-spec/.../api/*.json`
  (one JSON per endpoint; stability/visibility flags included). Every `public`
  + `stable`/`beta` endpoint is in contract scope; `experimental` endpoints are
  implemented when their backing component is, and tracked in the matrix.
- Response parity = canonical-JSON equality after normalization (TESTING §4):
  key order free, float tolerance per §2.3, volatile fields (took, node ids,
  uuids, timestamps) matched by shape, not value.
- Error parity: same HTTP status, same `error.type`, same `error.reason`
  template, same `root_cause` structure. Error **messages** are part of the
  contract — clients and Kibana parse them.
- Unknown/unsupported parameters: reject exactly like ES rejects them
  (400 + `illegal_argument_exception`…), never ignore. **No silent drops.**
- Deprecation parity: same `Warning` headers (code 299 format) for deprecated
  usage; deprecation is API surface, Kibana surfaces it.
- 8.x REST compatibility: `Accept/Content-Type: application/vnd.elasticsearch+json; compatible-with=8`
  honored with the same fallbacks ES 9.6.0 provides.
- Response headers: `X-Elastic-Product: Elasticsearch` is emitted **only
  behind a config flag, default off, pending legal review** (official clients
  refuse to talk without it — operators opt in consciously; MASTER_SPEC §10).

### 2.2 Query DSL, scoring — semantic

- Every query type in the 9.6.0 reference: same hit sets, same order.
- Scoring: BM25 and per-query scores equal within tolerance (§2.3); ties
  broken by the same criteria (score, then shard doc order semantics).
- `profile` and `explain` output: structurally compatible (same tree shape,
  same description templates); nanosecond timings obviously differ.

### 2.3 Numeric tolerance (normative)

- Scores/double aggregations: relative error ≤ 1e-6, OR same float32 after
  rounding where ES returns float32. Hit ORDER must still match exactly;
  if a tolerance-level score difference flips an order, that is a FAIL.
- Aggregations defined as approximate (cardinality/HLL++, percentiles/TDigest,
  significant_terms): identical algorithm + identical parameters + identical
  serialized sketch state (bit level where sketches ship across the wire in
  CCS/transport), so results are identical, not merely close.

### 2.4 Storage — bit

- Write path: segments written under the exact SPI codec names ES 9.6.0 writes
  (`Elasticsearch96` family wrapping `Lucene104Codec`; ARCHITECTURE §3.1).
  A Java 9.6.0 node must open, search, AND merge Rust-written segments.
- Read path: every codec generation ES 9.6.0 can read (Lucene 10.x line +
  backward codecs for N-1/N-2 per ES's support matrix, incl. archive/
  old-lucene-versions read-only support).
- Auxiliary files: translog format, `_state` metadata (cluster/index state on
  disk), keystore format — bit/format compatible so a Rust node can take over
  a Java node's data path in place (and vice versa for rollback).

### 2.5 Transport — bit (per negotiated version)

- Implements ES's binary protocol: `ES` prefix frames, handshake,
  TransportVersion negotiation, compression schemes, serialization via the
  StreamInput/StreamOutput registry mirror (ARCHITECTURE §3.3).
- For any negotiated TransportVersion, a message our node emits must be
  byte-parseable by the Java implementation of that version, and vice versa.
  Golden-corpus verified (TESTING §6).

### 2.6 Cluster membership — wire + behavioral

- Join/validation, master election, voting configurations, two-phase cluster
  state publication (diffs + full states), lag detection, node shutdown API —
  faithful to `server/.../cluster/coordination` such that Java nodes accept a
  Rust master and Rust nodes accept a Java master.
- Cluster state serialization: bit at transport level; custom metadata
  sections (incl. ported platform features) registered under ES's names.
- Allocation deciders produce equivalent decisions (behavioral), so a mixed
  cluster does not thrash shards.

### 2.7 Snapshots — bit (repository format)

- Restore any snapshot created by ES ≥ 8.x (per ES 9.6.0's own support).
- Snapshots created in Compatibility Mode are restorable by Java 9.6.0.
- All repository types ES bundles: fs, url, s3, gcs, azure (+ source-only,
  shared-cache behavior per matrix).

### 2.8 Configuration & ops — behavioral

- `elasticsearch.yml`, env var substitution (`${…}`), `ES_JAVA_OPTS` accepted
  (heap-related values interpreted sensibly, documented mapping), CLI tools
  parity for operational commands (`elasticsearch-keystore`,
  `elasticsearch-node`, cert tooling per security milestone).
- Unknown node settings fail startup exactly as ES does; archived index
  settings behave as in ES.
- Stats/info APIs (`_nodes/stats`, `_cluster/stats`, `_cat/*`): same JSON
  shapes incl. JVM-named sections, filled with honest native equivalents
  (documented mapping table, e.g. heap→process RSS/allocator stats). Values
  must never be fabricated to look like a JVM.

### 2.9 Ecosystem — semantic/behavioral

- Official clients (Java, Python, JS, Go, .NET, PHP, Ruby, Rust) pass their
  integration suites unmodified (product-check caveat in §2.1).
- Kibana 9.6 runs unpatched: system indices, security APIs, async-search,
  monitoring, task APIs it calls are in scope with their exact shapes.
- Logstash/Beats/Elastic Agent ingest without changes (bulk semantics, ILM
  bootstrap, template APIs, Fleet endpoints).

## 3. Version identity

In Compatibility Mode the engine reports `version.number = 9.6.0` plus
`version.build_flavor`-style fields identifying our distribution honestly in
non-gating fields. Rationale: clients/Kibana gate on the version number;
concealment vs. interop boundaries are documented per field, with legal
review before GA. Native Mode may report its own versioning.

## 4. Divergence registry (no silent divergence)

Any intentional, unavoidable, or discovered-too-costly divergence gets a row
in `DIVERGENCES.md`: layer, API/field, ES behavior, our behavior, reason,
impact, workaround. CI links failing conformance exemptions to a registry row;
an exemption without a row fails the build. The registry ships with releases.

## 5. Out-of-scope surfaces (MASTER_SPEC §3)

Out-of-scope APIs return ES's own error shapes for "feature not enabled"
where such a shape exists (e.g., license-feature errors), else 400 with a
documented `feature_not_supported` error type. They never fake success,
never return empty-success placeholders.

## 6. Component lifecycle

`unspecified → spec'd → implemented → verified`. The `verified` flag in
FEATURE_MATRIX.yaml is written exclusively by the conformance runner
(TESTING §8) — never by a human or an implementing agent.
