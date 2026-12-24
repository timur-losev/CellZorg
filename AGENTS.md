# AGENTS.md — operating rules for AI agents in this repository

This project reimplements Elasticsearch 9.6.0 in Rust under AGPL-3.0-only.
Legal cleanliness of provenance is a release criterion equal to correctness.
Violating the source-access rules below poisons work irreversibly — a tainted
component must be discarded and rebuilt clean-room by a different context.

Read order for any new session: this file → FEATURE_MATRIX.yaml (your
component's entry) → MASTER_SPEC.md → ARCHITECTURE.md → COMPATIBILITY.md →
TESTING.md. Do not start coding before reading your component's matrix entry.

## 1. Roles and context isolation

| Role | May read | Produces | May write code? |
|---|---|---|---|
| **Implementing agent** | Allowed sources for its component's strategy (§2), specs/, our repo | Rust code + L0 tests | Yes |
| **Research agent** | Anything public, incl. ELv2 sources and docs | Behavioral specs in `specs/`, test cases against public APIs | **No** — never code, never pseudo-code mirroring ELv2 structure |
| **Test/infra agent** | Our repo, triple/Apache test assets | Harnesses, corpora tooling, CI | Yes (test scope) |

- One session = one role. If a task needs both research and implementation,
  it is two tasks for two sessions.
- A spec written by a research agent must describe inputs, outputs, formats,
  semantics and edge cases — never internal structure of ELv2 code (no class
  names, no field names, no algorithm transcription beyond published docs).

## 2. Source access policy (per FEATURE_MATRIX strategy)

| Strategy | You may read and port from | Forbidden |
|---|---|---|
| `direct-port-agpl` | `sources/elasticsearch-9.6.0/{server,modules,libs,plugins,rest-api-spec,qa,test}` | anything under `x-pack/` |
| `port-from-opensearch` | the matrix entry's `source:` repo under `sources/` + core OpenSearch | `x-pack/` incl. its tests |
| `direct-port-apache` | Lucene, vendored Apache files named in the entry | `x-pack/` |
| `clean-room` | `specs/<component>/`, public Elastic docs, elasticsearch-specification, black-box behavior of a live ES node | **all ES source code**, even triple-licensed, unless the entry says otherwise; all ELv2 code and tests, always |
| `out-of-scope` | — (only error-surface work per COMPATIBILITY §5) | implementing the feature |

Absolute rules, all strategies:
- **Never open a file under `x-pack/` in an implementing context.** If a build
  file, import, or search result leads you there — stop, record it in the task
  notes, continue without it.
- A file's license = its header, not the repo default. If a header surprises
  you (e.g. Apache file inside server/), record it; when it contradicts the
  matrix entry, stop and escalate (§6).
- Versions are pinned by FEATURE_MATRIX `sources:`. Never "helpfully" consult
  a newer upstream version.

## 3. Provenance headers (mandatory in every new source file)

CI rejects files without one. Templates:

```rust
// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/codec/Elasticsearch96Codec.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
```

```rust
// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: opensearch-project/security 3.10.1.0
//   src/main/java/org/opensearch/security/auth/BackendRegistry.java
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: port
```

```rust
// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/esql/grammar.md
// No Elastic source code consulted.
```

One file, one method. If a file would mix ported and clean-room material,
split it. A crate never mixes provenance categories (ARCHITECTURE §2).

## 3a. Porting principle: contract vs. JVM artifact

When porting Java code, first classify each construct:

- **Contract** — anything observable on disk, on the wire, or through an API:
  file layouts, SPI names, byte orders, block sizes, error shapes, scoring
  math, iteration order. Copy these exactly, including the quirks.
- **JVM artifact** — constructs that exist only to serve the JVM: object/array
  pooling and buffer reuse against GC pressure, lazy clones of readers,
  `ByteArrayDataInput` recycling, finalizer dances, thread-pool shapes driven
  by GC pauses, boxing-avoidance contortions. Do NOT transliterate these.
  Replace them with idiomatic Rust (ownership, slices, lifetimes) that
  produces the same contract.

When unsure which of the two you are looking at, ask: "would a byte on disk,
on the wire, or in a response change if I did this differently?" If no, it is
an artifact. Record non-obvious classifications in code comments at the port
site ("JVM artifact: buffer reuse — replaced by slice borrows").

## 4. Work order protocol

Your task = one FEATURE_MATRIX component (or a named slice of one) + its
failing conformance tests. Done means:

1. The named L1/L2 slice is green (TESTING §3–4).
2. L0 tests ported/written alongside the code.
3. Provenance headers on every file; license gate green.
4. Every behavior gap you found is either fixed, or an explicit error path +
   a `notes:` addition in the matrix entry, or a DIVERGENCES.md row. Never a
   silent skip.
5. You did NOT touch the `verified` flag — only the conformance runner writes
   it (TESTING §8).

## 5. Hard prohibitions (each has bitten a real project)

1. No fake-success stubs. An unimplemented path returns the documented error
   (COMPATIBILITY §5), even "temporarily".
2. No silently ignored request parameters (COMPATIBILITY §2.1).
3. No generic consensus libraries for cluster coordination — port ES's own
   algorithm (ARCHITECTURE §3.2).
4. No invented SPI/codec/action/setting names — wire and disk compatibility
   depend on exact strings from the 9.6.0 sources.
5. No "Elastic"/"Elasticsearch" in crate names, binary names, or user-facing
   branding; compatibility statements only ("compatible with Elasticsearch").
   Exception (maintainer decision, 2026-12-24): a protocol value that
   Elasticsearch puts on the wire and clients compare byte for byte is
   copied exactly, like any other wire-contract string: the
   `X-elastic-product: Elasticsearch` response header and the
   `299 Elasticsearch-<version>-<hash>` warn-agent of deprecation `Warning`
   headers. It never becomes branding (names, banners, docs, logs).
6. No dependency additions without cargo-deny passing and a license ∈
   {Apache-2.0, MIT, BSD-2/3, ISC, Zlib, Unicode, AGPL-3.0-compatible};
   GPL-incompatible or source-unavailable deps are banned.
7. No editing generated artifacts by hand (FEATURE_MATRIX.yaml component data,
   conformance reports) — fix the generator or the source of truth instead.
8. No network fetching of Elastic source/docs snapshots into the repo; the
   mirror under `sources/` is the only sanctioned copy, updated by the
   maintainer's tooling.

## 6. Escalation

Stop and surface (task notes + matrix `notes:` proposal) instead of guessing
when: a license header contradicts the matrix; compatibility seems to require
ELv2-derived knowledge not in your spec; two documents here contradict each
other; a wire/disk format detail is undocumented and black-box tests are
inconclusive. An honest "blocked, here is why" is a successful outcome; an
unsourced assumption baked into code is not.

## 7. Commits

- One component slice per PR where feasible; PR title prefixed with the matrix
  component name (e.g. `es-cluster: join validation`).
- Commit message lists provenance for newly ported files (repo@version:path).
- Follow the repository's attribution conventions for agent-authored commits.

## 8. Repository map

```
MASTER_SPEC.md ARCHITECTURE.md COMPATIBILITY.md TESTING.md AGENTS.md
FEATURE_MATRIX.yaml      — component registry (generated; notes: editable)
DIVERGENCES.md           — divergence registry (append via PR, never silent)
tools/                   — matrix generator, license gate, corpus tooling
sources/                 — pinned read-only mirrors (ES 9.6.0, OpenSearch 3.10.1 + plugins)
specs/                   — clean-room behavioral specs (research agents write here)
crates/                  — the engine (one provenance category per crate)
test-oracles/            — Java-side corpus generators and capture rigs
```
