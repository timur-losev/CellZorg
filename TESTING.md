# TESTING — strategy and infrastructure

Status: draft v0.1 (2026-12-15). Verifies the clauses of COMPATIBILITY.md;
levels L0–L7 below. The conformance runner is the only writer of the
`verified` flag in FEATURE_MATRIX.yaml.

## 1. Test assets we inherit (licenses verified)

| Asset | Where | License | Use |
|---|---|---|---|
| REST API specs (JSON per endpoint) | `sources/elasticsearch-9.6.0/rest-api-spec/.../api/*.json` | triple → AGPL elected | Endpoint inventory, param validation, request generation |
| ES's own YAML REST tests (555 files) | `rest-api-spec/.../test/**` | triple → AGPL | L1 conformance, run verbatim |
| x-pack YAML REST tests | `x-pack/plugin/*/src/yamlRestTest` | **ELv2-only — research side only** | Behavioral reference for clean-room specs; NEVER executed from our repo |
| ES unit/integration tests | `server/**/src/test` | triple → AGPL | Ported alongside each direct-port component |
| Rolling-upgrade / mixed-cluster QA | `qa/` (root, not x-pack) | triple → AGPL | L5 harness blueprint |
| elasticsearch-specification | Apache-2.0 | Typed request/response models → property-based generators |
| Rally + rally-tracks | Apache-2.0 | L7 benchmarks |
| Lucene test-framework | Apache-2.0 | Codec corpus generation, BaseXxxFormatTestCase ports |
| OpenSearch plugin test suites | Apache-2.0 | Seed tests for port-from-opensearch components |

Rule mirror of ARCHITECTURE §6: ELv2 test files never enter implementation
contexts or our repository. For clean-room components, research agents distill
them into behavioral specs + fresh test cases expressed against public APIs.

## 2. The seven levels

| | What | Oracle | Gate for |
|---|---|---|---|
| L0 | Unit tests (ported + new) | assertions | every PR |
| L1 | Conformance: ES's YAML suites run against a single Rust node | expected blocks in YAML | every PR (touched slices), full nightly |
| L2 | Differential: same call → live ES 9.6.0 and Rust node, diff | live Java ES | every PR (touched APIs), full nightly |
| L3 | Storage: cross-read/write/merge segment corpora | Java Lucene/ES process | codec changes; nightly |
| L4 | Wire: golden-bytes transport corpora + live handshake matrix | captured frames; Java node | transport/serialization changes; nightly |
| L5 | Cluster: mixed-cluster scenarios, rolling replacement, chaos | cluster invariants | merge to main; release |
| L6 | Ecosystem: official clients' suites, Kibana, Logstash/Beats | their own test suites | weekly; release |
| L7 | Performance: Rally tracks, both modes | ES 9.6.0 baselines | weekly; release; MASTER_SPEC §6 targets |

## 3. L1 — conformance runner

A Rust runner executes ES's YAML test DSL (do/match/length/gte/is_true/skip,
features, setup/teardown) unmodified. Skips are only allowed via a
DIVERGENCES.md row id (COMPATIBILITY §4) or a matrix `not-yet-implemented`
state — the runner refuses anonymous skips.

Implementation (`crates/yaml-rest-runner`, a direct port of ES 9.6.0's
`test/yaml-rest-runner` and the REST parts of `test/framework`; the
`sources/` mirror carries neither `test/` nor `qa/`, so they are read from
the pinned `sources/es-9.6.0.tar.gz`):

```
yaml-rest-runner --target HOST:PORT [--reference HOST:PORT] [--filter TEXT]...
    [--relax D-0003] [--report FILE.jsonl] [--seed N] [--xpack] [--verbose]
```

- Suites: `rest-api-spec/src/yamlRestTest/resources/rest-api-spec/test`,
  API specs from `rest-api-spec/src/main/resources/rest-api-spec/api`.
  `--filter` keeps the tests whose `dir/file/name` path contains the text.
- `YAML_RUNNER_TRACE=FILE` (environment): every request is appended to FILE
  as `> METHOD path` and `< status in N ms` (or the error), to find the
  request a stalled run waits on.
- `--reference`: prerequisites (`cluster_features`, historical features from
  the node version, `capabilities`) are evaluated against a real ES 9.6.0
  node, so the tests counted against cz are exactly those ES itself runs;
  every request goes to `--target`. Without it the target is asked.
- Test selection assumes the rest-api-spec suite's own cluster: the
  INTEG_TEST distribution with the modules its `build.gradle` names and no
  x-pack (`xpack`/`no_xpack` prerequisites; `--xpack` flips this).
- The reference node is started with the settings of the suite's test
  cluster (test-clusters `DefaultSettingsProvider` plus the suite's own):
  `discovery.type=single-node`, `node.attr.testattr=test`,
  `node.processors=2`, disk watermarks `1b`,
  `script.disable_max_compilations_rate=true`,
  `indices.breaker.total.use_real_memory=false`,
  `cluster.deprecation_indexing.enabled=false`,
  `xpack.security.enabled=false`, `action.destructive_requires_name=false`
  and a `path.repo`; the JVM gets the suite's system properties
  (`-Dtests.testfeatures.enabled=true`, the feature flags the suite enables:
  `es.index_mode_feature_flag_registered`, `es.mapping_synthetic_vectors`,
  `es.random_sampling_feature_flag_enabled`,
  `es.slice_indexing_feature_flag_enabled`, and
  `es.dlm_searchable_snapshots_feature_flag_enabled=false`). The reference
  is a default distribution, which gates synthetic source on its license
  and falls back to stored source on a basic one, while the suite's
  INTEG_TEST cluster has no license check at all. To close that gap it
  runs with `xpack.license.self_generated.type=trial`. cz is started with
  `-Eaction.destructive_requires_name=false`, `-Enode.processors=2` (as of
  2026-12-28, the suite's processors) and the same `1b` disk
  watermarks (`-Ecluster.routing.allocation.disk.watermark.low=1b`, and
  `.high` and `.flood_stage` likewise). Never point the runner at the
  differential reference (:9200): its cleanup wipes every index.
- Cleanup after every test is ESRestTestCase's (`cleanUpCluster`). Like
  ESRestTestCase, it takes the x-pack path when a node of the target reports
  an `x-pack*` module. The reference is a default distribution, and in
  9.6.0 only that path removes data streams. The runner removes them on
  every target: a target that serves the data streams module but reports no
  x-pack module would keep a data stream a test leaves behind
  (`simulate.ingest/10_basic` leaves one), and its write index would then
  fail the index wipe of every later test. The
  ILM, SLM, rollup, CCR and searchable snapshot wipes are not ported; the
  runner names them at start when the target has those features. For
  partial nodes, a cleanup step answered with `feature_not_supported` or
  "no handler found" is skipped and counted, since the node cannot hold such
  objects. The index wipe has no such escape.
- Tests that fail against Elasticsearch 9.6.0 itself stay in the count
  and are listed here. `repositories/10_default_repository` (9 tests): its
  teardown deletes `test_repo_1` and `test_repo_2` with `catch: missing`,
  but no test removes both, and a delete of a repository that exists
  answers 200 (checked on the reference node, 2026-12-25: the first delete
  200, the second 404).
- Regex assertions (`match: /.../`, `catch: /.../`) use Java's `find()`
  semantics on Rust's engine. COMMENTS becomes verbose mode. `$` also
  matches before a final line terminator, so cat output ending in `\n`
  matches. `\Q...\E` becomes an escaped literal. `\<` and `\>` are the
  literal characters, as in Java (Rust's engine reads them as word
  boundaries). A pattern the engine cannot
  express (lookaround, backreferences) is reported as a runner error naming
  the pattern.
- A module's YAML suite runs against a node started with that module's
  test-cluster settings, the ones its Gradle build or `*ClientYamlTestSuiteIT`
  gives its cluster. `modules/reindex` needs
  `reindex.remote.whitelist=127.0.0.1:*,[::1]:*`
  (ReindexClientYamlTestSuiteIT); with it, `90_remote` and
  `95_parent_join` pass (11 of 11, 2027-01-02), the only failures
  without it, so all 202 tests of the suite that run pass (7 more are
  skipped by their prerequisites).
- Request bodies are sent as JSON only (ES randomizes among
  JSON/YAML/CBOR/SMILE); YAML response bodies are parsed, binary ones are
  reported as runner errors.
- `--relax D-0003` turns the missing `X-elastic-product` header check into a
  counted relaxation (DIVERGENCES D-0003, resolved 2026-12-24: cz-node
  sends the header, and runs since then go without the flag). `error_trace=true`, sent by
  cleanup and many tests, is accepted without `stack_trace` (D-0012).
- Known runner limitation: the YAML parser (libyaml) rejects
  `index/100_field_name_length_limit.yml` (line 119,
  `{_ignored:["..."]}`: a flow-mapping key followed by `:` with no space
  before the value), which SnakeYAML accepts; the suite is reported as a
  parse error, not run.
- Report: one JSON line per test (`{"test","status","messages"}`) and per
  parse error, written and flushed as each finishes, plus a per-directory
  summary on stdout.

- `path.repo` must be an empty directory at the start of every run.
  `tsdb/30_snapshot` deletes its repository registration in teardown but
  leaves the snapshot files behind. ES's test clusters get a fresh
  temporary `path.repo` each time; a second run against the same directory
  fails with `snapshot_name_already_in_use_exception`.

Reference baseline, measured on 2026-12-17: the full suite is 2,655 tests
in 554 files, plus the one file that does not parse. Against the reference
configured as above, 2,595 tests ran and 60 were skipped by prerequisites.
2,585 passed and 10 failed:

- 9 × `repositories/10_default_repository`. The suite fails against
  Elasticsearch 9.6.0 itself: its teardown expects
  `snapshot.delete_repository` to answer 404 (`catch: missing`) for
  repositories the tests never delete, and the node answers 200.
- `tsdb/30_snapshot`. It met a snapshot an earlier run had left in the same
  `path.repo` (see above). Rerun on its own against a clean repository, it
  passes.

The synthetic-source suites (`range/20_synthetic_source`,
`tsdb/25_id_generation` and others) fail on a basic license and pass with
the trial license, which confirms the license gap described above.

cz-node progress, against the same reference (prerequisites evaluated on
it, `--relax D-0003` until 2026-12-24, a fresh data path and `path.repo` per run; same 2,595
tests run, 60 skipped, 1 file unparsed; from the run at 2eab656 on, the runner parses that file
too, `index/100_field_name_length_limit.yml`, so 2,600 tests run):

| Date | cz-node at | Passed |
|---|---|---|
| 2026-12-17 | c3140b8 (before the REST router) | 79 (3.0%) |
| 2026-12-17 | the aliases slice | 166 (6.4%): no test that passed before fails; the 87 new passes are mostly the `indices.*_alias*` suites |
| 2026-12-17 | fields without terms | 181 (7.0%): no regressions; no 500 answers left |
| 2026-12-17 | multi-shard indices and multi-target search | 202 (7.8%): no regressions; 21 new passes (`indices.get_settings`, `indices.refresh`, `search/20_default_values`, `delete/30_routing`). Most of the 151 tests that stopped at "one shard only" now stop at their next gap |
| 2026-12-17 | ip, half_float and binary fields (98b62b7) | 211 (8.1%): no regressions; 9 new passes (versioned get, `exists`, ip `ignore_malformed`, the doc_values object-form and multi-value rejections) |
| 2026-12-17 | put mapping (b59d1f3) | 276 (10.6%): no regressions; 65 new passes, 60 of them `search/160_exists_query` (its setup puts mappings), 3 `indices.put_mapping/10_basic` |
| 2026-12-17 | close and open (79e8529) | 315 (12.1%): no regressions; 39 new passes (`indices.open`, `indices.get/10_basic`, `indices.get_mapping/50_wildcard_expansion`, `indices.put_mapping/all_path_options`, closed-index cases of `cat.segments` and `indices.get_alias`) |
| 2026-12-17 | request bodies in the source parameter, request media types (317a1f2) | 331 (12.8%): 17 new passes (13 of `search/160_exists_query`, `search/220_total_hits_object`, `delete/50_refresh`); one test now refused on purpose: `get/50_with_headers` asks for a YAML response, which cz used to answer in JSON and now answers feature_not_supported |
| 2026-12-17 | component and composable index templates (c5876ef) | 358 (13.8%): no regressions; 27 new passes (`cluster.component_template/10_basic`, `20_tracking`, `indices.get_index_template`, `indices.put_index_template/10_basic`, `20_tracking`). Templates are not yet applied at index creation in this build |
| 2026-12-17 | templates applied at index creation, legacy index templates (75a01ec) | 379 (14.6%): no regressions; 21 new passes (`indices.put_template/10_basic`, `indices.get_template`, `indices.exists_template`, `indices.put_index_template/15_composition`, `cat.templates/20_matching` comma rejection) |
| 2026-12-17 | simulate index template APIs, mget and get_source (10400ed) | 400 (15.4%): no regressions; 21 new passes (`get_source` 10/15/40/80, `mget` 10/12/13/14/15/17 and the true/false cases of 70_source_filtering, `indices.simulate_index_template` and `indices.simulate_template` 10_basic and 25_registry_installed) |
| 2026-12-18 | `_source` filtering, document field-name checks, JSON comments (b94f26d) | 418 (16.1%): no regressions; 18 new passes (11 of `search/10_source_filtering`, the 6 include/exclude cases of `mget/70_source_filtering`, `get_source/70_source_filtering`) |
| 2026-12-18 | update API, bulk update items (ed41777) | 433 (16.7%): no regressions; 15 new passes (14 of `update/*`, `bulk/40_source`) |
| 2026-12-18 | update index settings, index blocks (43f8254) | 446 (17.2%): no regressions; 13 new passes (9 of `indices.put_settings/*`, `indices.exists/20_read_only_index`, 3 of the simulate template APIs) |
| 2026-12-18 | add and remove index block APIs, ack timeouts, dense_vector mappings (a83493e) | 463 (17.8%): no regressions; 17 new passes (9 of `search.vectors/180_update_dense_vector_type`, 6 of `search.vectors/80_dense_vector_indexed_by_default`, 2 of `indices.blocks/10_basic`) |
| 2026-12-18 | dense_vector values: unindexed, flat and graph-less HNSW (84fe63f) | 474 (18.3%): no regressions; 11 new passes (5 of `search.vectors/45_knn_search_bit`, 2 of `search.vectors/45_knn_search_bit_flat`, `search.vectors/40_knn_search`, `search.vectors/42_knn_search_flat`, 2 of `search.vectors/270_dense_vector_query*`) |
| 2026-12-18 | scalar-quantized vectors, dense_vector confidence_interval (a96d633) | 492 (19.0%): no regressions; 18 new passes (7 of `search.vectors/171_knn_index_base64_encoded_vectors`, 4 of `search.vectors/180_update_dense_vector_type`, 2 each of `search.vectors/150_knn_search_missing_params`, `search.vectors/170_knn_search_hex_encoded_byte_vectors` and `search.vectors/42_knn_search_int8_flat`, `search.vectors/175_knn_query_hex_encoded_byte_vectors`) |
| 2026-12-18 | knn search: the knn section and knn query over flat and graph-less HNSW fields (51ae2a4) | 504 (19.4%): no regressions; 12 new passes (4 each of `search.vectors/170_knn_search_hex_encoded_byte_vectors` and `search.vectors/175_knn_query_hex_encoded_byte_vectors`, 2 of `search.vectors/190_knn_query-with-k-param`, `search.vectors/40_knn_search`, `search.vectors/45_knn_search_byte`) |
| 2026-12-18 | knn query inside bool queries; knn over int8 and int4 fields (b4c8985) | 514 (19.8%): no regressions; 10 new passes (5 of `search.vectors/150_knn_search_missing_params`, 2 of `search.vectors/180_update_dense_vector_type`, `search.vectors/120_knn_query_multiple_shards`, `search.vectors/170_knn_search_hex_encoded_byte_vectors`, `search.vectors/175_knn_query_hex_encoded_byte_vectors`) |
| 2026-12-18 | the fields option of search (5e04936) | 561 (21.6%): no regressions; 47 new passes (13 of `search/330_fetch_fields` and `search/520_fetch_fields`, 33 of the `search.vectors` knn suites that read `fields`: `40_knn_search`, `40_knn_search_cosine`, `42_knn_search_flat`, `42_knn_search_int8_flat`, `45_knn_search_bit`, `45_knn_search_bit_flat`, `45_knn_search_byte`, `110_knn_query_with_filter`; 1 of `search/200_ignore_malformed`) |
| 2026-12-18 | force merge and natural merges (9637d48) | 565 (21.8%): no regressions; 4 new passes (2 of `indices.forcemerge/10_basic`, `search.vectors/48_knn_search_on_disk_merge`, `search.vectors/180_update_dense_vector_type` flat → bbq_flat → bbq_hnsw). 47 tests now stop at a force merge of scalar-quantized vectors (`search.vectors/41_knn_search_byte_quantized`, `41_knn_search_half_byte_quantized`, `42_knn_search_int4_flat`) |
| 2026-12-18 | merges of scalar-quantized vectors, indexed bfloat16 vectors (47aebe2) | 647 (24.9%): no regressions; 82 new passes, all in `search.vectors`: 25 from the quantized merges (9 of `41_knn_search_byte_quantized`, 8 each of `41_knn_search_half_byte_quantized` and `42_knn_search_int4_flat`), 57 from bfloat16 (12 of `172_knn_query_base64_vectors`, 8 each of `42_knn_search_int8_flat_bfloat16`, `42_knn_search_int4_flat_bfloat16` and `41_knn_search_byte_quantized_bfloat16`, 7 each of `42_knn_search_flat_bfloat16`, `41_knn_search_half_byte_quantized_bfloat16` and `40_knn_search_bfloat16`) |
| 2026-12-18 | search sort (90d4132) and the can_match pre-filter (34c2f22) | 651 (25.1%): no regressions; 4 new passes, all from sort (`search/330_fetch_fields/Test ignore malformed`, `search/90_search_after/search with search_after parameter`, `search/95_sort_mixed_numeric_types/Simple sort` and `Sort missing values sort last`); the suites can_match unblocks still fail on other missing features (date field formats, date_nanos, scroll, float ranges, index sorting) |
| 2026-12-18 | numeric term, terms and range queries (92ab132) | 667 (25.7%): no regressions; 16 new passes, all in `search/510_range_query_out_of_bounds` (the float and half_float range tests: bounds at and beyond the type limits, gte/lte and gt/lt pairs) |
| 2026-12-18 | date formats (63e4f5f) | 673 (25.9%): no regressions; 6 new passes: `search/500_date_range` (the four tests on a `uuuu` year format), `search/630_format_sort_missing_dates` and `search/90_search_after` `date` (sort values printed and search_after parsed with a custom format) |
| 2026-12-18 | synthetic _source (a93513d) | 702 (27.1%): no regressions; 29 new passes: 7 of `get/100_synthetic_source`, 7 of `indices.create/20_synthetic_source` (disabled objects and roots, text fallback), 7 of `search/400_synthetic_source`, 4 of `mapping/20_synthetic_source` (text with keyword multi-fields), 2 of `mget/90_synthetic_source`, `indices.recovery/20_synthetic_source` and `search/350_binary_field/binary synthetic source`; most synthetic suites still fail on index.mode, nested, copy_to, ignore_malformed, keep arrays and dynamic runtime |
| 2026-12-18 | nested objects (e662c05) | 735 (28.3%): no regressions; 33 new passes: all 32 of `search/161_exists_query_within_nested_query` and `indices.put_index_template/15_composition/Index template mapping merging`; most other nested suites stop at explicit refusals: dense_vector fields inside nested objects and knn on them (`search.vectors/100_knn_nested_search`, `132_knn_filter_nested_levels`), the nested limit index settings (`create/70_nested`), synthetic _source with nested objects, inner_hits, field_caps and the `fields` option on nested fields |
| 2026-12-19 | index sorting (893d7e7) | 737 (28.4%): no regressions; 2 new passes, both of `indices.sort/20_nested` (a sorted index with nested objects, and the refused sort on a field under a nested object); the other `indices.sort` suites stop at settings this node refuses: `index.auto_expand_replicas` and `index.routing.rebalance.enable` (`10_basic`), `index.mode: columnar` (`30_multi_value`, `40_high_cardinality`); index-sorted logsdb and tsdb indices wait for `index.mode` |
| 2026-12-19 | index.auto_expand_replicas and index.routing.rebalance.enable (69ced69) | 739 (28.5%): no regressions; 2 new passes, `create/60_refresh/Refresh` and `delete/50_refresh/Refresh` (both create their index with `routing.rebalance.enable: none`); `indices.sort/10_basic` now gets past its settings and stops at scroll and mapping runtime fields |
| 2026-12-19 | index.mode standard and lookup, index-level search limits, `q` refusing query string syntax (12a4dc0) | 748 (28.8%): no regressions; 9 new passes: the three lookup-index tests of `indices.create/10_basic`, `tsdb/10_settings/routing_path is not allowed in standard mode`, three of `search/30_limits` (the result window, a negative `from` in the body and in the URL) and both of `search/630_ids_query` |
| 2026-12-19 | dynamic templates (c39957f), search bodies validated before index resolution (e476b72), a debug-build overflow in the terms writer (2693866) | 752 (29.0%): no regressions; 4 new passes: three of `indices.create/30_dynamic_template` (single-valued match, lists in match/unmatch, a wildcard match_mapping_type with an unmatch_mapping_type array) and `search.vectors/60_dense_vector_dynamic_mapping` (float arrays in nested objects follow a float template); the other dynamic-template suites stop at the geo_bounding_box query (`bulk/11_dynamic_templates`), deprecation warning headers (the duplicate-name tests, D-0006), `subobjects`, `copy_to` and the dynamic dense_vector mapping of long float arrays |
| 2026-12-19 | external versioning (d551f33), the get field mapping API (07af1e0) | 769 (29.6%): no regressions; 17 new passes: `index/35_external_version`, `index/36_external_gte_version`, `delete/25_external_version` and `delete/26_external_gte_version`, 12 of `indices.get_field_mapping` (`10_basic`, `20_missing_field`, `40_missing_index` and the index and field wildcards of `50_field_wildcards`), and `search/110_field_collapsing/Test collapse with inner_hits and missing name fails` (its setup indexes with external versions); the one other get_field_mapping test stops at the `include_defaults` parameter |
| 2026-12-19 | query boosts, constant_score, dis_max, named queries and Lucene's query rewrite (138b723) | 783 (30.2%): no regressions; 14 new passes: `search/410_named_queries` (both tests), `Knn search with _name` of `search.vectors/40_knn_search` and its bfloat16 twin, `dis_max query with knn query` of `search.vectors/140_knn_query_with_other_queries` and `190_knn_query-with-k-param`, and the `kNN search plus query` and `kNN multi-field search with query` tests of the half-byte and int4 quantized suites (41_, 42_ and their bfloat16 twins), which boost a term query; the named-query scores match ES to the last bit once a boolean query is rewritten as Lucene rewrites it |
| 2026-12-19 | search stored_fields and docvalue_fields (944da62) | 797 (30.7%): no regressions; 14 new passes: `search/100_stored_fields`, six of `search/10_source_filtering` (the docvalue_fields tests, URL parameter included, and `fields in body` with and without source), four of `search/520_fetch_fields` (stored fields, _ignored and _seq_no through stored_fields, stored fields beside the `fields` option), `search/30_limits/Docvalues_fields size limit`, `search/330_fetch_fields/Test disable _source loading` and `search/200_ignore_malformed/_ignored is still returned with explicit list of stored fields`; the remaining docvalue_fields tests stop at a numeric `format` (java.text.DecimalFormat, refused), dense_vector doc values and range field types |
| 2026-12-19 | get and mget stored_fields (09bcd8d) | 807 (31.1%): no regressions; 10 new passes: `get/20_stored_fields`, `mget/20_stored_fields`, `get/70_source_filtering`, `get/100_synthetic_source/stored text`, `get/120_stored_fields_ignored` (_ignored through stored_fields), and the routing tests that read a document back with stored_fields: `create/40_routing`, `get/40_routing`, `index/40_routing`, `mget/40_routing` and `update/40_routing` |
| 2026-12-19 | prefix, wildcard and regexp queries (5716201) | 818 (31.5%): no regressions; 11 new passes: the dv-only keyword tests of `search/390_doc_values_search` (case-insensitive term and wildcard, match, prefix, regexp, terms, wildcard), `search/171_term_query` (case-insensitive term on a blank keyword), `search/30_limits/Prefix length limit`, `search/610_columnar_ignore_above` (keyword ignore_above) and `search.vectors/120_knn_query_multiple_shards/Hybrid search combines scores from knn and other queries` |
| 2026-12-19 | standard and knn retrievers, terminate_after, min_score (53dfeb7) | 835 (32.2%): no regressions; 17 new passes: `search.retrievers/10_standard_retriever` (basic, filter, filter no query, multi filter, multi sort, search after, single sort, terminate after, empty body), `search.retrievers/20_knn_retriever` (kNN retriever, base64 query_vector, optional num_candidates, visit_percentage), `search.vectors/190_knn_query-with-k-param` (knn query within the standard retriever), `count/30_min_score`, and the negative terminate_after tests of `count/10_basic` and `search/260_parameter_validation` |
| 2026-12-19 | time series doc-values format, ZSTD codecs, binary docvalue_fields (168a145) | 836 (32.2%): no regressions; 1 new pass: `search/350_binary_field/binary` (docvalue_fields of a binary field); the time series format and the codecs are reached by few suite tests outside the index modes that still answer feature_not_supported |
| 2026-12-19 | doc-values skip index, queries over doc-values-only fields, ip queries (51039d8) | 846 (32.6%): no regressions; 10 new passes, all in `search/390_doc_values_search`: match, range and terms on number fields, match and terms on a boolean field, match and range on a date field, and match, range and terms on an ip field, each with only doc values enabled |
| 2026-12-19 | time_series index mode settings and mappings (fe2628a) | 884 (34.1%): 40 new passes, 39 of them in `tsdb/`: settings validation (`10_settings`: routing_path and sort refusals, empty start and end times, routing required), the `@timestamp` mapping (`15_timestamp_mapping`), dimension and metric mappings (`05_dimension_and_metric_in_non_tsdb_index`, `20_mapping`), `140_routing_path/missing dimension on routing path field`, the refusals of routing, updates and routed searches (`90_unsupported_operations`, the routing tests of `26_` and `27_id_generation`), plus `indices.resolve_index/30_resolve_index_mode_filter/teardown`; 2 regressions, `get/100_synthetic_source/_doc_count` and `search/400_synthetic_source/_doc_count`: the new check on fields named like metadata fields refused the dynamic mapping a root `_doc_count` key used to get; fixed in 7881793, where such keys reach their metadata mappers |
| 2026-12-19 | documents of time_series indices (4809353) | 923 (35.6%): no regressions; 39 new passes, 35 of them in `tsdb/`: the id generation suites with and without a synthetic `_id` (`26_id_generation_synthetic_id_false` 12, `27_id_generation_synthetic_id_true` 11: create and index on top of an old document, get, delete, routing_path over objects and deep objects, and the ids query of the stored-`_id` variant), `40_search` (query a dimension, query a metric, aggregate a dimension), `120_counter_fields` (avg, stats, sum, value count), `10_settings` (start and end time bounds), `15_timestamp_mapping` (write without a timestamp, the explicit timestamp meta field), `90_unsupported_operations/noop update`, the tsdb deletes of `delete/71_` and `72_tsdb_synthetic_id_*`, and the root `_doc_count` key of `get/100_synthetic_source` and `search/400_synthetic_source` (fixed in 7881793) |
| 2026-12-19 | `_tsid` and `_ts_routing_hash` in search, the terms aggregation's order (ea1340b) | 939 (36.2%): no regressions; 16 new passes, 15 of them in `tsdb/`: `40_search` (aggregate the tsid, query tsid fails, sort by tsid), `50_alias` (index into an alias, search an alias), `60_add_dimensions` (5: dimensions added by dynamic templates over index and bulk, and by put mapping), `26_` and `27_id_generation` (generates a consistent id, and the ids query of the synthetic-id variant), `90_unsupported_operations` (aggregate on `_id`, sort by `_id`), plus `search.vectors/190_knn_query-with-k-param/Aggregations with collected number of docs depends on k param` (a terms order) |
| 2026-12-19 | the `date_nanos` field type (27b1814) | 951 (36.6%): no regressions; 12 new passes: `index/80_date_nanos` (dates after 1970 and before 2262), `search/240_date_nanos` (2: sorting date_nanos only fields, doc value fields across date and date_nanos), `search/90_search_after` (2: date_nanos, format sort values), `search/630_format_sort_missing_dates` (format sort values for missing date_nanos), `tsdb/10_settings` (5: start and end time bounds with data_nano, the default and empty time bound values) and `tsdb/15_timestamp_mapping/date_nanos`. `240_date_nanos`'s third test needs `date_histogram` |
| 2026-12-19 | ES812 postings and the time_series text norms default (b41f8f6) | 951 (36.6%): no regressions; no new passes, as expected of an on-disk format change: the ES812 postings format (the default of the time_series mode and of `index.use_legacy_postings_format`, `_id` bloom delegate included) and text fields without norms in time_series indices write segments byte-identical with 9.6.0 (`tools/diff_disk.py` scenarios `es812_flush`, `es812`, `tsdb_text`, and the earlier ones unchanged) |
| 2026-12-19 | the total fields limit settings (37bbd6d) | 956 (36.8%): no regressions; 5 new passes: `indices.create/20_synthetic_source` (4: object, empty object, nested object with unmapped fields and unmapped arrays, kept in `_ignored_source` beyond `index.mapping.total_fields.limit` with `ignore_dynamic_beyond_limit`) and `tsdb/20_mapping` (`dynamic: false` matches `routing_path`) |
| 2026-12-19 | `synthetic_source_keep` arrays (98503d7) | 974 (37.5%): no regressions; 18 new passes: `indices.create/21_synthetic_source_stored` (17: field, index and object `synthetic_source_keep` arrays over root, nested and object arrays, field ordering, the legacy `store_array_source`), kept by the `.offsets` doc values of keyword, ip, number, date and boolean fields and `_ignored_source` elsewhere, and `mapping/20_synthetic_source` (text with an ignored multi-field and multiple values, in order) |
| 2026-12-19 | mapping parameter default settings (76dfca6) | 976 (37.6%): no regressions; 2 new passes: `get/100_synthetic_source` 'fields with ignore_malformed' (malformed values kept for synthetic source, 13e8275) and `search/530_ignore_above_stored_source` 'date ignore_above index level setting' (`index.mapping.ignore_above` and its siblings `ignore_malformed` and `coerce` at index creation) |
| 2026-12-19 | the logsdb index mode (8ab7734) | 994 (38.3%): no regressions; 18 new passes: `logsdb/10_settings` (14: the mode's default `@timestamp` sort and its host.name variants, sort overrides, the routing path refusal, the default timestamp mapping) and `logsdb/20_source_mapping` (4: synthetic `_source` by default, stored allowed, disabled and include/exclude refused) |
| 2026-12-20 | sub-aggregations (8642c28) | 1001 (38.6%): no regressions; 7 new passes: `tsdb/40_search` 'aggregate a metric' and 'aggregate a tag', `tsdb/70_dimension_types` (keyword, long and ip dimensions) and `tsdb/140_routing_path` (2), all of which aggregate under `terms` |
| 2026-12-20 | histogram and date_histogram (4e221ca) | 1002 (38.6%): no regressions; 1 new pass: `search/240_date_nanos` 'date histogram aggregation with date and date_nanos mapping'. The histogram tests themselves sit in the aggregations module's corpus (54 of 641, from 46) |
| 2026-12-20 | cluster state and nodes info (3a505eb) | 1029 (39.7%): no regressions; 27 new passes: `cluster.state` 10_basic (2), 20_filtering (10) and 30_expand_wildcards (3), `nodes.info` 10_basic (2), 30_settings (1) and 50_metrics (9). The 7 nodes.info tests still failing read the JVM, thread pool and transport sections (DIVERGENCES D-0034) |
| 2026-12-20 | desired nodes (88a4151) | 1072 (41.3%): no regressions; 43 new passes: `cluster.desired_nodes` 10_basic (40) and 20_dry_run (3). The 11 tests of 11_old_format and one of 20_dry_run are skipped by their prerequisites |
| 2026-12-20 | field capabilities (7ac17f8) | 1096 (42.2%): no regressions; 24 new passes: `field_caps` 10_basic (14), 20_meta, 30_index_filter, 40_time_series (2), 60_non_empty_fields and 70_index_mode, and `tsdb` 05_dimension_and_metric_in_non_tsdb_index (1) and 110_field_caps (3). The 13 field_caps tests still failing create indices with runtime mappings (50_fieldtype_filter) or passthrough objects (80_passthrough), which are not supported yet |
| 2026-12-20 | term vectors (551873c) | 1099 (42.4%): no regressions; 3 new passes: `termvectors` 10_basic, `mtermvectors` 20_deprecated and 30_routing 'routing'. The other term vectors tests wait for all active shard copies (mtermvectors/10_basic, termvectors/30_realtime), or need `index.translog.flush_threshold_size` (termvectors/20_issue7121) or `_routing.required` (mtermvectors/30_routing 'requires routing') |
| 2026-12-20 | waiting for active shard copies (66496fc) | 1107 (42.7%): no regressions; 8 new passes: the 60_realtime_refresh tests of `get`, `exists`, `get_source` and `mget`, `mtermvectors` 10_basic (3) and `termvectors` 30_realtime, which create their indices with `wait_for_active_shards: all` or index with a shard count to wait for |
| 2026-12-20 | required routing (5c6688a) | 1110 (42.8%): no regressions; 3 new passes: `bulk/10_basic` 'Missing required _routing only fails that item', `mget/40_routing` and `mtermvectors/30_routing` 'requires routing' |
| 2026-12-20 | translog index settings (55d545a) | 1113 (42.9%): no regressions; 3 new passes: `indices.create/10_basic` 'Create index without soft deletes', `indices.stats/20_translog` 'Translog retention settings are no long supported', `termvectors/20_issue7121` 'Term vector API should return 'found: false' for docs between index and refresh' |
| 2026-12-20 | cluster settings API (256d735) | 1116 (43.0%): no regressions; 3 new passes: `cluster.put_settings/10_basic` 'Test put and reset persistent settings' and 'Test put and reset transient settings', `indices.delete/20_destructive_wildcard` 'Delete nonexistent concrete index with wildcard expansion disallowed' |
| 2026-12-20 | `match_only_text` field type and synonyms management APIs (d19faf2) | 1166 (44.9%): no regressions; 50 new passes, all in `synonyms/*` (10_synonyms_put 10, 20_synonyms_get 11, 30_synonyms_delete 3, 40_synonyms_sets_get 6, 50_synonym_rule_put 6, 60_synonym_rule_get 3, 70_synonym_rule_delete 6, 100_synonyms_no_system_index 5); the other 19 synonyms cases need custom analyzers, and `search/397_match_only_text_doc_values_multiterm_search` (12) needs `doc_values` on `match_only_text` |
| 2026-12-20 | index statistics (205b64e) | 1210 (46.6%): no regressions; 44 new passes: 37 in `indices.stats/*` (11_metric 9, 14_groups 8, 10_index 8, 12_level 4, 20_translog 3, 30_segments 2, 15_open_closed_state, 70_write_load, 80_search_load), `count/40_stats` (4, the `stats` parameter), `indices.flush/10_basic` 'Flush parameters validation' and 'Flush stats', `bulk/12_noop` 'Noop' |
| 2026-12-20 | cat APIs for aliases, counts, health, templates, indices, shards and segments (c7df14e) | 1259 (48.5%): no regressions; 49 new passes, all in `cat.*`: `cat.aliases` 14 (10_basic 10, 40_hidden 3, 30_json), `cat.indices` 10 (10_basic 5, 20_hidden 5), `cat.templates` 10 (10_basic 6, 20_matching 4), `cat.segments/10_basic` 5, `cat.shards/10_basic` 5, `cat.health/10_basic` 3, `cat.count/10_basic` 2 |
| 2026-12-20 | cat APIs for the master, node attributes, plugins, pending tasks, repositories, snapshots, recovery and allocation; the shard recovery API (86ddb6f) | 1287 (49.6%): no regressions; 28 new passes: `cat.allocation/10_basic` 9, `indices.recovery/10_basic` 7, `cat.recovery/10_basic` 5, `cat.nodeattrs/10_basic` 2, `cluster.pending_tasks/10_basic` 2, and 'Help' in `cat.plugins`, `cat.repositories` and `cat.snapshots` |
| 2026-12-20 | node statistics, `GET /_nodes/stats` (2b1d901) | 1312 (50.6%): no regressions; 25 new passes: `nodes.stats` 23 (11_indices_metrics 15, 10_basic 3, 40_store_stats 2, 70_repository_throttling_stats, 80_allocation_stats, 90_fs_watermark_stats), `search.vectors/220_dense_vector_node_index_stats` 2 |
| 2026-12-20 | custom analyzers from index settings and the `_analyze` API (e087204) | 1323 (51.0%): no regressions; 11 new passes, all in `indices.analyze`: 10_analyze 5 (Array text, Basic test, Custom filter in request, Detail response with Analyzer, Index and field), 20_analyze_limit 3, 21_analyze_max_char_count 3 |
| 2026-12-20 | keyword normalizers: custom normalizers from index settings, applied when indexing, in queries, in `fields` and in synthetic source (43579db) | 1328 (51.2%): no regressions; 5 new passes, all with synthetic source: `mapping/20_synthetic_source` 3 (synthetic_source text with normalized keyword, with default, with and without skip store original value), `mget/90_synthetic_source` 2 (keyword with normalizer, keyword with non-lowercase normalizer) |
| 2026-12-20 | synonym and synonym_graph filters with inline rules, and the synonym, multi-phrase and token-graph queries of `match` and `match_phrase` (830fc2d) | 1328 (51.2%): no regressions, no new passes: every synonyms YAML test reads its rules from a synonym set (`synonyms_set`), which this commit still refuses, and the other tests with synonym filters fail later on features not yet ported (highlighting, `match` options); the new HTTP cases (synonym-analysis.json, search-synonyms.json) carry this slice |
| 2026-12-20 | synonym sets: synonym and synonym_graph filters that read their rules from the `.synonyms` index (`synonyms_set`), loaded when an index opens and reloaded with the search analyzers (219371d) | 1344 (51.8%): no regressions; 16 new passes, all synonym-set tests: `synonyms/80_synonyms_from_index` 4, `synonyms/90_synonyms_reloading_for_synset` 3, `synonyms/91_multiple_synsets_per_filter` 5, `synonyms/110_synonyms_invalid` 3, `synonyms/30_synonyms_delete` 1 |
| 2026-12-20 | the flattened field type: its root and keyed fields indexed byte for byte as ES does, their queries, `fields`, `docvalue_fields`, sort and terms aggregations on the root (aef0ebf) | 1357 (52.3%): no regressions; 13 new passes: `search/340_flattened` 6, `search/530_ignore_above_stored_source` 4, `search/600_flattened_ignore_above` 2, `search/330_fetch_fields` 1. Most of the 40 flattened failures need what this slice refuses: mapped sub-fields and passthrough, synthetic source, the binary doc values of time_series and logsdb indices |
| 2026-12-20 | the intervals query: every rule (match, any_of, all_of, prefix, wildcard, regexp, fuzzy, range) and filter but the script filter, scored as Lucene's IntervalQuery (f0b8811) | 1382 (53.3%): no regressions; 25 new passes, all in `search/230_interval_query`; its one failure left runs on a columnar index |
| 2026-12-20 | every option of `match`, `match_bool_prefix`, the fuzzy query, `minimum_should_match` and `adjust_pure_negative`, sloppy phrases, multi-term rewrites against the reader (deac28a) | 1389 (53.5%): no regressions; 7 new passes, six in `search/310_match_bool_prefix` and the doc-values fuzzy query of `search/390_doc_values_search` |
| 2026-12-20 | `match_phrase_prefix`: prefixes expanded against the reader, `max_expansions`, `slop`, zero-term and synonym handling (7f67862) | 1389 (53.5%): no regressions and no new passes; the suites do not test `match_phrase_prefix` beyond what passed before, and the HTTP cases (`match-phrase-prefix.json`) compare 145 of 145 |
| 2026-12-20 | `multi_match`: every type, fields and patterns with boosts, `cross_fields` groups by analyzer, `tie_breaker`, the builder's checks and messages (195440a) | 1398 (53.9%): no regressions, 9 new passes (the `multi_match` tests of search/310_match_bool_prefix); the HTTP cases (`multi-match.json`) compare 233 of 233 |
| 2026-12-20 | `combined_fields`: BM25F over the fields, the fields' analyzers and similarities checked, synonyms and token graphs, `zero_terms_query`, the builder's checks and messages (e42d5ed) | 1399 (53.9%): no regressions, 1 new pass (search/360_combined_fields) |
| 2026-12-20 | `simple_query_string`: Lucene's simple syntax (operators, phrases with slop, prefixes, fuzzy terms, precedence), fields and patterns with boosts, `flags`, `quote_field_suffix`, `analyze_wildcard`, lenient parts, the builder's checks and messages (82abd9f) | 1399 (53.9%): no regressions and no new passes; the HTTP cases (`simple-query-string.json`) compare 1083 of 1083 |
| 2026-12-20 | `query_string`: Lucene's classic query parser, QueryStringQueryBuilder and its parser (fields and patterns, groups, phrases, wildcards, regexps, fuzzy terms, ranges, boosts, `_exists_`, lenient parts, the builder's checks and messages), the URI `q` parameter as a query_string query, `index.query_string.lenient`, ranges on keyword, text and boolean fields (6a7d32e) | 1411 (54.4%): no regressions, 12 new passes (query_string and URI `q` searches and counts, regexp limits, ranges on doc-values-only keyword and boolean fields, the query_string query on a flattened field, `preserve_existing` settings, and four tsdb fetches that search with a query_string query); the HTTP cases (`query-string.json`) compare 1487 of 1488 |
| 2026-12-20 | query parse checks: the shape of an inner query (an empty clause, a missing object, a key after the query), the nesting depth and clause count limits, unknown query names with suggestions, the value types of `bool`, `match_all` and `ids` options, empty `term` and `range` bodies, a `_count` body that fails to parse (3965ac8) | 1411 (54.4%): no regressions, no new passes (the checks answer malformed queries no YAML test sends); the HTTP cases (`bool-parse.json`) compare 256 of 256, `combined-fields.json` 144 of 144, `simple-query-string.json` 1136 of 1136 |
| 2026-12-20 | span queries: the `span_*` builders (term, or, near with gaps, not, first, containing, within, multi over wildcard, prefix, regexp, range and fuzzy queries, field masking), their parse and build failures, and phrases over token graphs built as span queries (82f3fa3) | 1411 (54.4%): no regressions, no new passes (the one YAML test with a span query also needs `index_prefixes` on a text field); the HTTP cases (`span-queries.json`) compare 198 of 198, `span-graph.json` 164 of 164, `simple-query-string.json` 1137 of 1137 |
| 2026-12-20 | flattened mapped sub-fields: the `properties` of a flattened field (keyword, numeric, date, boolean and ip sub-fields indexed from their keys, queried, sorted and aggregated by their full names), their serialization and updates, synthetic source of flattened fields over the keyed doc values (`ignore_above` values from their stored copy), terms aggregations and sorting on a key, the `passthrough` parameter validated (90f4f2c) | 1423 (54.8%): no regressions, 12 new passes (`get/100_synthetic_source` flattened fields, `search/340_flattened` mapped sub-fields, `search/540_ignore_above_synthetic_source` mapping-level settings); the HTTP cases (`flattened-properties.json`) compare 132 of 132 |
| 2026-12-21 | subobjects false and pass-through objects: `subobjects: false` at the root and on objects (dotted fields kept flat, objects below flattened into dotted names, auto-flattening and its errors), `passthrough` objects and their priorities, the root aliases of their fields in field capabilities, queries, field patterns, sorting and fetched fields (3190bb7) | 1442 (55.6%): no regressions, 19 new passes (`field_caps/80_passthrough`, `index/91_metrics_no_subobjects`, `index/92_subobjects_false_dynamic_false`, `indices.put_index_template/15_composition`, `indices.put_mapping/10_basic`, `search/330_fetch_fields`, `search/340_flattened` passthrough); the HTTP cases (`subobjects.json`) compare 182 of 182 |
| 2026-12-21 | range field types and date math: integer_range, long_range, float_range, double_range, date_range and ip_range (mapping parameters, indexing as range points, binary doc values, synthetic source, fetched and docvalue fields, range, term and terms queries with the intersects, within and contains relations, date math in bounds) (efe87c8) | 1460 (56.3%): no regressions, 18 new passes (`range/10_basic`, `range/20_synthetic_source`, `search/330_fetch_fields`, `search/640_range_docvalue_fields`); the HTTP cases (`range-fields.json`) compare 199 of 199 |
| 2026-12-21 | cluster statistics (`_cluster/stats`: indices, nodes, mappings and analysis statistics, the search usage telemetry of the search requests, dense vector field statistics) (77944a2) | 1474 (56.8%): no regressions, 14 new passes (`cluster.stats/10_basic`, `cluster.stats/20_indexing_pressure`, `cluster.stats/30_ccs_stats`, `search.vectors/60_dense_vector_dynamic_mapping`, `search.vectors/70_dense_vector_telemetry`); the HTTP cases (`cluster-stats.json`) compare 19 of 19 |
| 2026-12-21 | search highlighting (the unified highlighter in weight matches mode over whole values and keyword fields: HighlightBuilder parsing and errors, passages, tags and encoders, score order, highlight_query, max_analyzed_offset) (0fe1f43) | 1480 (57.0%): no regressions, 6 new passes (`search/510_fragment_trimming_fix`, `search.highlight/70_number_of_fragments`, `search.highlight/issue69009`); the HTTP cases (`highlight.json`) compare 29 of 29 |
| 2026-12-21 | the JDK sentence and word break iterators (clean-room crate cr-break-iterator) in the unified highlighter, offsets in postings, nested fields highlighted (fbb51be) | 1496 (57.6%): no regressions, 16 new passes (`search.highlight/10_unified` combined_fields and multi_match, `search.highlight/30_max_analyzed_offset` 6, `search.highlight/50_synthetic_source` 8 unified, `search/510_fragment_trimming_fix`); highlight.json 30 of 30, highlight-fragments.json 24 of 24 |
| 2026-12-21 | the plain highlighter (Lucene's highlight package: WeightedSpanTermExtractor over a one-document memory index, QueryScorer, the null, simple and span fragmenters; ES PlainHighlighter), fvh's term vector check (c3c1a55) | 1512 (58.3%): no regressions, 16 new passes (`search.highlight/30_max_analyzed_offset` 6 plain, `40_keyword_ignore` plain, `50_synthetic_source` 4 plain and 2 fvh errors, `70_number_of_fragments` 3); highlight-plain.json 38 of 38 |
| 2026-12-21 | the fvh highlighter (Lucene's vectorhighlight package: FieldQuery, FieldTermStack, FieldPhraseList, the frag list and fragments builders, the simple and break-iterator boundary scanners; ES FastVectorHighlighter) (5bc590c) | 1518 (58.5%): no regressions, 6 new passes (`search.highlight/20_fvh` 2, `50_synthetic_source` 4 fvh); highlight-fvh.json 49 of 49 |
| 2026-12-21 | n-gram tokenizers and filters (token_chars, index.max_ngram_diff), the english analyzer, the unified highlighter's matched_fields (630550f) | 1521 (58.6%): no regressions, 3 new passes (`search.highlight/60_unified_matched_fields` 3); analysis-ngram.json 116 of 116, highlight-matched-fields.json 23 of 23 |
| 2026-12-21 | the unified highlighter's term extraction mode (8980f42) | 1525 (58.8%): no regressions, 4 new passes (`search.highlight/10_unified` 3, `search.highlight/40_keyword_ignore` 1); highlight-term-mode.json 150 of 150 |
| 2026-12-21 | `dense_vector` fields inside nested objects in `_source`, nested fields in `fields`, the inner hits of nested queries (8ed53eb) | 1541 (59.4%): no regressions, 16 new passes (`search/330_fetch_fields` 3, `search.inner_hits/10_basic` 1, `search.vectors/160_knn_query_missing_params` 5, `search.vectors/240_source_synthetic_dense_vectors` 4, `search.vectors/242_source_dense_vectors_not_indexed` 3); nested-vectors.json 52 of 52, inner-hits.json 54 of 54 |
| 2026-12-21 | knn searches on `dense_vector` fields inside nested objects (with their inner hits), filtered knn searches on hnsw fields (b1859d3) | 1582 (61.0%): no regressions, 41 new passes (`search.vectors/100_knn_nested_search` 7, `101_knn_nested_search_bits` 4, `130_knn_query_nested_search` 8, `132_knn_filter_nested_levels` 2, `160_knn_query_missing_params` 1, `40_knn_search` 3, `40_knn_search_bfloat16` 3, the `42_knn_search_*flat*` files 6, `45_knn_search_bit` 2, `45_knn_search_bit_flat` 1, `45_knn_search_byte` 3, `60_knn_search_filter_alias` 1); nested-knn.json 50 of 50, knn-filter.json 132 of 132, knn-filter-multi-leaf.json 21 of 21 |
| 2026-12-21 | the `dense_vector` query: exact scoring of a vector against a query vector, alone or inside `bool`, `dis_max` and `constant_score` (bcdea73) | 1605 (61.8%): no regressions, 23 new passes (`search.vectors/270_dense_vector_query` 11, `270_dense_vector_query_bfloat16` 4, `270_dense_vector_query_bit` 2, `270_dense_vector_query_byte` 3, `270_dense_vector_query_int4_hnsw` 2, `270_dense_vector_query_int8_hnsw` 1); dense-vector-query.json 279 of 279 |
| 2026-12-21 | completion fields: their mapping, indexing (weights, multi-fields), the Completion104 postings format with its suggester FSTs, index stats (c2b05a3) | 1606 (61.9%): no regressions, 1 new pass (`get/100_synthetic_source` 1); completion-field.json 63 of 63; the other tests that use completion fields also need the suggester or text fielddata |
| 2026-12-21 | the completion suggester: prefix, fuzzy and regex suggestions, skip_duplicates, across shards, suggest-only searches; completion multi-fields (5318192) | 1615 (62.2%): no regressions, 9 new passes (`suggest/20_completion` 7, `suggest/50_completion_with_multi_fields` 1, `indices.stats/40_updates_on_refresh` 1); completion-suggest.json 84 of 84 |
| 2026-12-21 | text field data: sorting on `fielddata: true` text fields, the per-shard field data cache with its memory statistics, `fielddata_frequency_filter`, `_cache/clear`, `_cat/fielddata` (232d460) | 1643 (63.3%): no regressions, 28 new passes (`indices.stats/13_fields` 23, `indices.clear_cache/10_basic` 3, `cat.fielddata/10_basic` 2); fielddata.json 66 of 66 |
| 2026-12-21 | global ordinals: built by terms aggregations over several segments and by `eager_global_ordinals` at refresh, cached per searcher, their memory, build times and value counts in the field data statistics (ec28cef) | 1647 (63.5%): no regressions, 4 new passes (`indices.stats/90_global_ordinals` 4); global-ordinals.json 52 of 52 |
| 2026-12-21 | aggregations and docvalue_fields on text field data: terms and value_count over uninverted terms, the fielddata-disabled errors, docvalue_fields of text field data (c35e1eb) | 1647 (63.5%): no regressions, no new passes; text-aggs.json 24 of 24 |
| 2026-12-21 | scroll: the search `scroll` parameter, `_search/scroll` rounds, clear_scroll, keep alives and their cluster settings, scroll statistics (cf9e602) | 1664 (64.1%): no regressions, 17 new passes (scroll basics, clear and keep alive, window limits with scroll, pre-filter shard size); scroll.json 100 of 100 |
| 2026-12-21 | sliced scroll: the search body's `slice` by `_id` terms or a numeric doc-values field, `index.max_slices_per_scroll` (7aa6896) | 1667 (64.2%): no regressions, 3 new passes (scroll/12_slices); sliced-scroll.json 132 of 132 |
| 2026-12-21 | terms aggregation options: shard_size, min_doc_count, shard_min_doc_count, show_term_doc_count_error, execution_hint, collect_mode (1e5de28) | 1667 (64.2%): no regressions, no new passes; terms-options.json 325 of 325 |
| 2026-12-21 | terms aggregations: include and exclude (patterns, values, partitions) and boolean fields (1cee430) | 1667 (64.2%): no regressions, no new passes (the runner covers the rest-api-spec suite, whose aggregation tests need other features); include-exclude.json 434 of 434, bool-terms.json 88 of 88 |
| 2026-12-21 | `missing` on terms aggregations; multi-search, and indices options on search and count (27491fe) | 1674 (64.5%): no regressions, 7 new passes (msearch/10_basic, 11_status, 40_routing; search/80_indices_options closed and missing index); msearch.json 149 of 149 |
| 2026-12-21 | point in time, and index.search.idle.after (9e25714) | 1680 (64.7%): no regressions, 6 new passes (search/350_point_in_time basic, wildcard, slicing, index filter, invalid id; indices.stats/100_search_idle); pit.json 100 of 100. The PIT msearch test fails on a `match` query over `_index` |
| 2026-12-21 | completion context mappings (fc58f14) | 1686 (65.0%): no regressions, 6 new passes (suggest/30_context: category, path, geo, multi contexts, duplicates, skip_duplicates); completion-contexts.json 170 of 170 |
| 2026-12-21 | typed_keys and the term suggester (7826873) | 1687 (65.0%): no regressions, 1 new pass (suggest/10_basic); typed-keys.json 27 of 27, term-suggest.json 81 of 81 |
| 2026-12-21 | shingle token filter (ed6c987) | 1687 (65.0%): no regressions, no new passes (the shingle suites are in modules/analysis-common, outside this set); shingle.json 262 of 262 |
| 2026-12-21 | phrase suggester, allow_partial_search_results (3da7555) | 1691 (65.2%): no regressions, 4 new passes (suggest/30_context, suggest/40_typed_keys, search/500_date_range's two bad-dates tests); phrase.json 218 of 218 |
| 2026-12-21 | copy_to (7b4c78b) | 1706 (65.7%): no regressions, 15 new passes (indices.create/20_synthetic_source's ten copy_to tests, mapping/10_copy_to, search.vectors/206_dense_vector_copy_to's three, search.vectors/60_dense_vector_dynamic_mapping); copy_to.json 228 of 228 |
| 2026-12-21 | field collapsing (a15794d) | 1723 (66.4%): no regressions, 17 new passes (search/110_field_collapsing's eleven, 111_field_collapsing_with_max_score's four, 115_multiple_field_collapsing, search.retrievers/10_standard_retriever's collapse); collapse.json 313 of 313 |
| 2026-12-21 | version and seq_no_primary_term (d15b807) | 1728 (66.6%): no regressions, 5 new passes (search/110_field_collapsing's inner_hits version and seq_no, search/300_sequence_numbers' two, search.inner_hits/10_basic's nested doc version); version.json 98 of 98 |
| 2026-12-21 | knn rescore_vector (bef574b) | 1737 (66.9%): no regressions, 9 new passes (search.vectors' 40_knn_search, 40_knn_search_bfloat16, 42_knn_search_flat, 42_knn_search_flat_bfloat16, 45_knn_search_bit, 45_knn_search_bit_flat and 45_knn_search_byte: rescoring non-quantized vectors, and searching without data dimensions); rescore-vector.json 594 of 594 |
| 2026-12-21 | cluster allocation explain (5411531) | 1762 (67.9%): no regressions, 25 new passes (all of cluster.allocation_explain/10_basic: the request in the URL and the body, its errors, an unassigned replica, a started primary and a closed index); alloc-explain.json 156 of 156 |
| 2026-12-21 | health report (49ebd7f) | 1773 (68.3%): no regressions, 11 new passes (health: the basic report, the file settings, master stability, shards availability, disk, shards capacity and data stream lifecycle indicators, verbose and not); health-report.json 51 of 51 |
| 2026-12-21 | snapshot repositories (6a5a8c7) | 1783 (68.7%): no regressions, 10 new passes (snapshot.get_repository/10_basic, cat.repositories/10_basic, health/40_repository_integrity and nodes.stats/70_repository_throttling_stats: registering, listing and verifying fs repositories, their cat view, nodes stats metric and health indicator); repositories.json 112 of 112 |
| 2026-12-21 | listing, creating and deleting snapshots (e18ef0a) | 1801 (69.4%): no regressions, 18 new passes (snapshot.get/10_basic, snapshot.create/10_basic, snapshot.delete/10_basic, cat.snapshots/10_basic and snapshot.get_repository/20_repository_uuid: snapshots listed, created in the blob store format and deleted, with the repository uuid); snapshots-read, snapshots-create and snapshots-delete all byte-identical |
| 2026-12-21 | restoring snapshots (61ede90) | 1804 (69.5%): no regressions, 3 new passes (snapshot.restore/10_basic and tsdb/30_snapshot: indices restored from a snapshot, whole or one of them, time series indices included); snapshots-restore.json 51 of 51 |
| 2026-12-21 | snapshot status and clone (b04b1e8) | 1808 (69.7%): no regressions, 4 new passes (snapshot.status/10_basic: a snapshot's status read from the repository, a missing one failing or ignored; snapshot.clone/10_basic: a clone sharing the source's files); snapshots-status.json 27 of 27, snapshots-clone.json 43 of 43 |
| 2026-12-21 | restoring the global state of snapshots (df6fc9c) | 1808 (69.7%): no regressions, no new passes (no YAML test restores a global state); snapshots-global.json 26 of 26 |
| 2026-12-21 | the cluster reroute API (345ab6d) | 1814 (69.9%): no regressions, 6 new passes (cluster.reroute/10_basic, 11_explain and 20_deprecated_response_filtering: reroutes with and without commands, explained, the ignored metric parameter); reroute.json 99 of 99 |
| 2026-12-22 | the desired balance API (96136c4) | 1825 (70.3%): no regressions, 11 new passes (cluster.desired_balance/10_basic: the stats, the cluster balance stats with node weights, the routing table, the cluster info, the reset); desired-balance.json 19 of 19 |
| 2026-12-22 | the rescore section (2f8a4a8) | 1826 (70.4%): no regressions, 1 new pass (search/30_limits/Rescore window limits); rescore.json 120 of 120 |
| 2026-12-22 | the shard request cache (cac6f24) | 1826 (70.4%): no regressions, no new passes (the suite checks no request cache figures); request-cache.json 76 of 76 |
| 2026-12-22 | _cat/nodes and the task manager (9f186bb) | 1835 (70.7%): no regressions, 9 new passes (cat.nodes 3, cat.tasks 2, tasks.list 2, tasks.get, tasks.cancel); cat-nodes.json 39 of 39, tasks.json 102 of 102 |
| 2026-12-22 | thread pools (cd455ea) | 1837 (70.8%): no regressions, 2 new passes (cat.thread_pool, nodes.info thread_pool metric); thread-pool.json 31 of 31 |
| 2026-12-22 | circuit breakers (8baef62) | 1840 (70.9%): no regressions, 3 new passes (cat.circuit_breaker 2, msearch/50_circuit_breaker); circuit-breaker.json 62 of 62 |
| 2026-12-22 | the cluster info API and HTTP statistics (9131839) | 1847 (71.2%): no regressions, 7 new passes (cluster.info 6, nodes.stats http metric); cluster-info.json 24 of 24 |
| 2026-12-22 | indexing pressure (027b60b) | 1849 (71.3%): no regressions, 2 new passes (nodes.stats/50_indexing_pressure); indexing_pressure_probe.py 27 of 27 writes charge the same |
| 2026-12-22 | pass-through aliases (bb6597e) | 1849 (71.3%): no regressions, no new passes; passthrough-queries.json 70 of 70 |
| 2026-12-22 | HNSW graphs (8d4bae4) | 1849 (71.3%): no regressions, no new passes; hnsw_graph_probe.py 10 of 10 cases, graph files equal and 96 of 96 searches |
| 2026-12-22 | the columnar and logsdb_columnar index modes' settings and mappings (4c3ae57) | 1865 (71.9%): no regressions, 16 new passes (mapping/60_columnar_runtime_fields 4, mapping/42_doc_values_on_failure 3, mapping/70_columnar_prefix_dynamic_properties 3, mapping/40_doc_values_multi_value 2, mapping/41_doc_values_nullability 2, indices.create/10_basic 2); about 100 index creations and mapping updates answered as the reference answers them |
| 2026-12-22 | documents in the columnar and logsdb_columnar index modes (ca945db) | 1901 (73.3%): no regressions, 36 new passes (search/398_keyword_doc_values_multiterm_search 12, mapping/42_doc_values_on_failure 10, mapping/40_doc_values_multi_value 3, mapping/41_doc_values_nullability 3, get/130_columnar_source 2, mapping/70_columnar_prefix_dynamic_properties 2, search/610_columnar_ignore_above 2, indices.sort/30_multi_value 1, search/400_columnar_default_field 1); the columnar document probes (indexing, get, queries, sort, merges) answered as the reference answers them, apart from explicit not-supported errors for aggregations, collapse and docvalue_fields on keyword columns |
| 2026-12-22 | aggregations, collapse and docvalue_fields over the columnar modes' keyword columns (bd7e5aa) | 1901 (73.3%): no regressions, no new passes; the columnar document probes answer terms aggregations with sub-aggregations, collapse and docvalue_fields as the reference does |
| 2026-12-22 | ip fields in the columnar and logsdb_columnar index modes (3151b35) | 1921 (74.0%): no regressions, 20 new passes (search/395_binary_doc_values_search 18, mapping/40_doc_values_multi_value 1, search/400_columnar_default_field 1); the columnar ip probes (queries, sorting, aggregations, docvalue_fields, synthetic source) answer as the reference does |
| 2026-12-22 | index sorting on the columnar keyword and ip fields, the `_id` mapping's mode, the columnar default fields (6c38d39) | 1934 (74.5%): no regressions, 13 new passes (indices.sort/40_high_cardinality 6, index/110_columnar_id 3, indices.sort/30_multi_value 3, search/400_columnar_default_field 1); the index sort and `_id` mode probes answer as the reference does |
| 2026-12-22 | aggregations on the columnar `_id`, text doc values, columnar text answered from its values (98e1929) | 1952 (75.2%): no regressions, 18 new passes (search/396_text_doc_values_multiterm_search 12, search/398_columnar_text_without_terms 4, search/400_synthetic_source 2); the text doc values probes answer as the reference does, apart from D-0001 shard wrapping and the explicit phrase refusal on columnar text indexed without positions |
| 2026-12-22 | columnar prefix_properties, the dynamic_strings settings (6a46ba7) | 1971 (76.0%): no regressions, 19 new passes (mapping/70_columnar_prefix_dynamic_properties 17, indices.create/40_dynamic_strings_auto_keyword 2); the prefix_properties probes answer as the reference does |
| 2026-12-22 | the columnar `on_failure` failure column, keyword multi-fields in columnar modes, term on `_ignored` (60bd0c3) | 1983 (76.4%): no regressions, 12 new passes (mapping/42_doc_values_on_failure 7, mapping/40_doc_values_multi_value 3, mapping/41_doc_values_nullability 1, search/200_ignore_malformed 1); the on_failure probes answer as the reference does |
| 2026-12-22 | the `columnar_stored` source mode, `_ignored_source` in binary doc values with the time-series doc values format (9c8e0d8) | 1994 (76.8%): no regressions, 11 new passes (get/130_columnar_source 9, mapping/42_doc_values_on_failure 2); the columnar_stored probes answer as the reference does (logsdb synthetic source has no reference: the reference's basic licence stores its source) |
| 2026-12-22 | match_only_text doc values in every mode, text's doc-values sub-parameters dropped (4085866) | 2006 (77.3%): no regressions, 12 new passes (search/397_match_only_text_doc_values_multiterm_search 12); the match_only_text probes answer as the reference does, apart from the explicit errors the matrix lists |
| 2026-12-22 | flattened binary doc values, keyed slots in document order in columnar, per-key array offsets (c7c53e2) | 2013 (77.6%): no regressions, 7 new passes (search/650_columnar_flattened_root_values 4, search/340_flattened 1, search/610_columnar_ignore_above 1, tsdb/70_dimension_types 1); the flattened probes answer as the reference does, apart from the reference's stored logsdb source (basic licence) |
| 2026-12-22 | geo_point fields and nested objects under synthetic source (2c7a0c3) | 2030 (78.2%): no regressions, 17 new passes (indices.create/20_synthetic_source 5, indices.create/21_synthetic_source_stored 5, logsdb/10_settings 2, tsdb/161_nested_fields_synthetic_id_false 2, tsdb/162_nested_fields_synthetic_id_true 2, tsdb/20_mapping 1); the nested and geo_point probes answer as the reference does, apart from the reference's stored source (basic licence) |
| 2026-12-22 | sparse_vector fields (901a1fd) | 2042 (78.7%): no regressions, 12 new passes (search.vectors/90_sparse_vector 4, search.vectors/250_source_synthetic_sparse_vectors 4, search.vectors/230_source_exclude_vectors 3, cluster.stats/10_basic 1); the sparse_vector probe answers as the reference does, apart from error wrapping covered by D-0001, the reference's `_inference_fields` in field_caps, and its stored source (basic licence) |
| 2026-12-22 | indices_boost and the diversify retriever (4d00a00) | 2059 (79.3%): no regressions, 17 new passes (search.retrievers/result-diversification/10_mmr_result_diversification_retriever 11, search/40_indices_boost 6); the remaining MMR failures need function_score and the suppressed failures' failed_shards (D-0001) |
| 2026-12-22 | function_score queries (927b287) | 2065 (79.6%): no regressions, 6 new passes (search/610_function_score 3, search.vectors 140 and 190 function_score with knn 2, the MMR retriever over arbitrary shards 1); named function_score queries with script_score need Painless |
| 2026-12-22 | Painless score scripts, exact knn searches of quantized fields (a9e3cb8) | 2119 (81.7%): no regressions, 54 new passes (search.vectors 41_ and 42_ quantized and flat suites 42: cosine similarity, rescore vector score consistency, filters; search.vectors 100, 110 and 130 knn with filters and nested 7, search/112_field_collapsing_with_rescore 2, search.retrievers/20_knn_retriever 2, search/410_named_queries 1); the script rescorer, script fields and the field API come next |
| 2026-12-22 | the script rescorer, the field API in score scripts, script fields (7de0106) | 2124 (81.8%): no regressions, 5 new passes (search/620_rescore_script 3, search/30_limits script_fields size limit 1, search.retrievers/10_standard_retriever min score 1); explain of rescored hits and dates in scripts come next |
| 2026-12-22 | Painless constant folding and control-flow checks, runtime fields in mappings (e32a39c) | 2138 (82.4%): no regressions, 14 new passes (field_caps/50_fieldtype_filter 8, tsdb runtime field checks 3, indices.create invalid runtime field type 1, indices.sort runtime field shadowing a sort field 1, cluster.stats script-less runtime fields 1); runtime fields are not evaluated yet |
| 2026-12-22 | rollover over aliases (f6982be) | 2152 (82.9%): no regressions, 14 new passes (indices.rollover: the conditions, dry runs, typeless mappings and the unknown target); the max_size condition still lacks its deprecation warning (D-0006) and data streams do not roll over yet |
| 2026-12-22 | index shrink, split and clone (d9f5c10) | 2163 (83.4%): no regressions, 11 new passes (indices.clone 3, indices.split 8: split via API and from 1 to N, illegal targets, source mappings, routing_partition_size 1, routing required, nested); shrink waits on the allocation filters, partitioned sources and `_routing` doc values are refused |
| 2026-12-22 | index allocation filters and merge scheduler settings (5a4889e) | 2172 (83.7%): no regressions, 9 new passes (indices.shrink 3, tsdb/80_index_resize 3, copy settings on split and clone 2, indices.put_settings inverted merge scheduler settings 1) |
| 2026-12-22 | partitioned routing and `_routing` doc values (9b23fce) | 2183 (84.1%): no regressions, 11 new passes (indices.split 7: routing_partition_size more than 1 and nested, partitioned `_routing` doc values, routing required with doc values; get/41_routing_doc_values 2; simulate templates with a routing partition size 2) |
| 2026-12-22 | the explain API and `explain` in search requests (70ea712) | 2190 (84.4%): no regressions, 7 new passes (explain/10_basic 2, explain/20_source_filtering, explain/30_query_string, range/30_explain on a range field, search/210_rescore_explain, search/620_rescore_script with explanation) |
| 2026-12-22 | search profiling (00cfd3d) | 2203 (84.9%): no regressions, 13 new passes (search/370_profile 12: query, collector, rescore, fetch sub-phases and the DFS phase of knn searches; search.vectors/100_knn_nested_search inner_hits and profiling) |
| 2026-12-22 | the `dfs_query_then_fetch` search type (667b6fe) | 2204 (84.9%): no regressions, 1 new pass (search/370_profile dfs profile for search with dfs_query_then_fetch) |
| 2026-12-22 | explanations of function_score, span, intervals and combined_fields queries (00b2181) | 2204 (84.9%): no regressions, no new passes (the corpus does not explain these queries) |
| 2026-12-22 | `bbq_hnsw` and `bbq_flat` dense_vector fields (8cb913f) | 2238 (86.2%): no regressions, 34 new passes (search.vectors 41_knn_search_bbq_hnsw 9, 41_knn_search_bbq_hnsw_bfloat16 8, 42_knn_search_bbq_flat 7, 42_knn_search_bbq_flat_bfloat16 6, 270_dense_vector_query_bbq_hnsw 3; 131_knn_query_nested_inner_hits_score on a quantized field, the native euclidean correction fused) |
| 2026-12-22 | dense_vector dims from the first document, float arrays mapped dynamically as dense_vector (d6be9cc) | 2251 (86.7%): no regressions, 13 new passes (search.vectors 60_dense_vector_dynamic_mapping 9, 40_knn_search and 40_knn_search_bfloat16 `Dimensions are dynamically set`, 171_knn_index_base64_encoded_vectors base64 dimensions, 260_knn_lookup_query_builder field that is not a vector) |
| 2026-12-22 | ingest pipeline put, get and delete (c75b7a2) | 2241 (86.4%): 20 regressions, 10 new passes (ingest/10_basic 5, ingest/20_tracking 5). The regressions (snapshot.create, clone, delete, get, get_repository, restore and status, tsdb/30_snapshot) are snapshots refusing the cluster state's new `ingest` custom, which a deleted pipeline leaves behind as an empty list; fixed in the next code commit |
| 2026-12-22 | ingest pipelines at index time, the ingest custom in snapshots (169d8ad) | 2266 (87.3%): no regressions against run 160 (run 161's 20 snapshot regressions fixed), 15 new passes (ingest/10_basic 5, ingest/20_tracking 5, cat.component_templates 3, bulk/90_pipeline, indices.put_index_template/15_composition with pipelines) |
| 2026-12-22 | repositories.default_repository, the resolve index API (31cb007) | 2271 (87.5%): no regressions, 5 new passes (indices.resolve_index). The nine repositories/10_default_repository tests now pass their bodies and fail only in their teardown, whose `catch: missing` on deleting a repository that still exists gets 200 |
| 2026-12-23 | stored `_source` enabled, includes and excludes, the recovery source (d99df56) | 2276 (87.7%): no regressions, 5 new passes (get_source/85_source_missing, logsdb/20_source_mapping include/exclude, search.inner_hits with a disabled `_source`, cluster.stats/40_source_modes) |
| 2026-12-23 | the nested and array objects limits, the distance_feature query, `now` in query date math (408e001) | 2290 (88.2%): no regressions, 14 new passes (index/110_array_objects_limit ×6, create/70_nested ×2, search/250_distance_feature ×3, search/390_doc_values_search distance_feature ×2, tsdb/130_position_fields distance_feature) |
| 2026-12-23 | the indices segments API (1f88554) | 2295 (88.4%): no regressions, 5 new passes (indices.segments/10_basic) |
| 2026-12-23 | response filtering, `filter_path` (42d0df2) | 2299 (88.6%): no regressions, 4 new passes (search/70_response_filtering ×2, nodes.stats/20_response_filtering, search/650_columnar_flattened_root_values) |
| 2026-12-23 | data stream lifecycle in templates (681fff9) | 2303 (88.7%): no regressions, 4 new passes (cluster.component_template/10_basic: the three lifecycle tests and the default rollover) |
| 2026-12-23 | geo_bounding_box and geo_distance queries (913ad26) | 2307 (88.9%): no regressions, 4 new passes (tsdb/130_position_fields: geo bounding box query, geo distance query; bulk/11_dynamic_templates ×2) |
| 2026-12-23 | _geo_distance sort, geo_bounds and geo_centroid (e281cbc) | 2311 (89.1%): no regressions, 4 new passes (tsdb/130_position_fields: geo_bounds and geo_centroid on a position field, geo_distance sort, avg on a position field unsupported) |
| 2026-12-23 | geohash_grid and geotile_grid, geo_point null_value (49adf0a) | 2314 (89.2%): no regressions, 3 new passes (index/90_geo_point: a single null value and a null value in an array; tsdb/130_position_fields: multi-valued position fields unsupported) |
| 2026-12-23 | simulate.ingest (90bb952) | 2322 (89.5%): no regressions, 8 new passes (simulate.ingest/10_basic: pipelines, the index in the path, pipeline substitutions, templates and mapping validation) |
| 2026-12-23 | resolve_cluster and voting config exclusions (49ad46b) | 2335 (90.0%): no regressions, 13 new passes (indices.resolve_cluster/10_basic_resolve_cluster: aliases, closed and missing indices, no expression and the optional params; cluster.voting_config_exclusions/10_basic: exclusions of unknown node ids and names, their errors and the cluster state without exclusions) |
| 2026-12-23 | extended_stats and weighted_avg aggregations (f8ead8f) | 2337 (90.1%): no regressions, 2 new passes (tsdb/120_counter_fields: extended stats and weighted avg over counter fields) |
| 2026-12-23 | index.disable_sequence_numbers (8717a6a) | 2343 (90.3%): no regressions, 6 new passes (search/310_sequence_numbers_disabled: bulk responses, term and range queries, sort and seq_no_primary_term; update/110_seq_no_disabled) |
| 2026-12-23 | runtime fields in search (5ce2b9d) | 2348 (90.5%): no regressions, 5 new passes (tsdb/05_dimension_and_metric_in_non_tsdb_index: runtime fields shadowing dimensions and metrics; tsdb/150_runtime_fields: shadowing refused in time-series indices; tsdb/20_mapping: runtime fields matching routing_path) |
| 2026-12-23 | HNSW graphs of every format (0b2ed0f) | 2357 (90.8%): no regressions, 9 new passes (search.vectors/180_update_dense_vector_type: indexing, flushing and merging across index type updates; search.vectors/220_dense_vector_node_index_stats: dense_vector off_heap sizes of every format) |
| 2026-12-23 | HNSW graphs in merges (9ef3e7d) | 2357 (90.8%): no regressions, no new passes (merged segments of float, byte and bit vectors now carry their HNSW graph; the YAML suites read results, not graphs) |
| 2026-12-23 | HNSW graphs in merges of quantized and bfloat16 vectors (c1f5da7) | 2357 (90.8%): no regressions, no new passes (merged int8, int4, bbq and bfloat16 segments now carry their HNSW graph) |
| 2026-12-23 | sorted vector merges, nested graph searches (6520ec8) | 2357 (90.8%): no regressions, no new passes (index-sorted merges of vector fields and graph walks over nested vectors; the YAML suites search small nested indices exhaustively) |
| 2026-12-23 | dense_vector doc values, lookup query vector builder (9c75b05) | 2367 (91.2%): no regressions, 10 new passes (dense_vector `docvalue_fields` as arrays and base64, the `lookup` query vector builder and its errors) |
| 2026-12-23 | dynamic runtime fields, _source.mode as a no-op (a5b6908) | 2374 (91.5%): no regressions, 7 new passes (`dynamic: runtime` under synthetic source, `_source.mode` in put mapping) |
| 2026-12-23 | cardinality aggregation (c3aa7f7) | 2375 (91.5%): no regressions, 1 new pass (cardinality of a time_series counter field) |
| 2026-12-23 | percentiles, percentile_ranks, median_absolute_deviation (de5c0a9) | 2378 (91.6%): no regressions, 3 new passes (the t-digest aggregations over a time_series counter field) |
| 2026-12-23 | rank_feature fields and query, rescorer retriever (6548719) | 2383 (91.8%): no regressions, 5 new passes (four rescorer retriever tests, `_feature` fetched through `fields`) |
| 2026-12-23 | composite aggregation (a224816) | 2386 (91.9%): no regressions, 3 new passes (composite aggregations on `_tsid` and on a field backed only by a doc values skipper) |
| 2026-12-23 | pipeline aggregations (2f5a7e8) | 2386 (91.9%): no regressions, no new passes (the pipeline tests are in the aggregations module's suite: 176 to 272 of 641) |
| 2026-12-23 | filter, filters, global and missing aggregations, aggregation meta (9456fa5) | 2387 (92.0%): no regressions, 1 new pass (a filter aggregation over `_tsid` refused as not searchable); in the aggregations module's suite 272 to 305 of 641 |
| 2026-12-23 | range, date_range and ip_range aggregations (c46f1cc) | 2388 (92.0%): no regressions, 1 new pass (multisearch with typed_keys, which uses a range aggregation); in the aggregations module's suite 305 to 322 of 641 |
| 2026-12-23 | geo_distance aggregation (ccc5d34) | 2388 (92.0%): no regressions, no new passes (its tests are in the aggregations module's suite: 322 to 324 of 641) |
| 2026-12-23 | ip_prefix aggregation (2e27d39) | 2388 (92.0%): no regressions, no new passes (its tests are in the aggregations module's suite: 324 to 338 of 641) |
| 2026-12-23 | nested and reverse_nested aggregations, composite under filter and nested (61fee35) | 2388 (92.0%): no regressions, no new passes (their tests are in the aggregations module's suite: 338 to 351 of 641) |
| 2026-12-23 | bucket orders on sub-aggregation paths (c3dd1af) | 2388 (92.0%): no regressions, no new passes (their tests are in the aggregations module's suite: 351 to 356 of 641) |
| 2026-12-23 | terms value_type and metric missing values (cb31d3b) | 2388 (92.0%): no regressions, no new passes (their tests are in the aggregations module's suite: 356 to 378 of 641) |
| 2026-12-23 | bucket_script and bucket_selector pipeline aggregations, Painless arrays (df42200) | 2388 (92.0%): no regressions, no new passes (their tests are in the aggregations module's suite: 378 to 402 of 641) |
| 2026-12-23 | moving_fn pipeline aggregation (10ac72e) | 2388 (92.0%): no regressions, no new passes (its tests are in the aggregations module's suite: 402 to 425 of 641) |
| 2026-12-23 | validate query API (5b8887e) | 2391 (92.1%): no regressions, 3 new passes (indices.validate_query) |
| 2026-12-23 | kNN search API and shard stores API (cda0ff5) | 2396 (92.3%): no regressions, 5 new passes (indices.shard_stores, search.vectors 40_knn_search) |
| 2026-12-23 | search shards API and node removal prevalidation (cc6575b) | 2402 (92.6%): no regressions, 6 new passes (search_shards, cluster.prevalidate_node_removal) |
| 2026-12-23 | more_like_this query (f68856e) | 2406 (92.7%): no regressions, 4 new passes (mlt) |
| 2026-12-23 | terms lookup (800886f) | 2409 (92.8%): no regressions, 3 new passes (search 150_rewrite_on_coordinator, 170_terms_query) |
| 2026-12-23 | post_filter (fe967db) | 2409 (92.8%): no regressions, no new passes (no YAML test uses post_filter; probed against 9.6.0) |
| 2026-12-23 | force_synthetic_source (ceeb92f) | 2412 (92.9%): no regressions, 3 new passes (get, mget and search force_synthetic_source_ok) |
| 2026-12-23 | dense_vector synthetic source (8dee74d) | 2414 (93.0%): no regressions, 2 new passes (get 100_synthetic_source indexed and non-indexed dense vectors) |
| 2026-12-23 | index setting defaults (78c6846) | 2418 (93.2%): no regressions, 4 new passes (indices.get_settings 30_defaults, tsdb default sort field, logsdb ignore dynamic beyond limit default, indices.create dynamic string defaults) |
| 2026-12-23 | scaled_float (64562f0) | 2420 (93.3%): no regressions, 2 new passes (indices.create 20_synthetic_source with copy_to, with disabled doc_values) |
| 2026-12-23 | token_count (bfe64c7) | 2422 (93.3%): no regressions, 2 new passes (search 330_fetch_fields nested field with sibling DocValueFetcher, token_count inside nested field) |
| 2026-12-23 | inner hits highlighting, stored-field highlighting, completion multi-fields (27fea25) | 2430 (93.6%): no regressions, 8 new passes (search.inner_hits 20_highlighting x3, search.highlight 20_fvh multiple nested documents, suggest 50_completion_with_multi_fields x4) |
| 2026-12-23 | queries on _index and _index_mode, terms on _ignored (57b7581) | 2434 (93.8%): no regressions, 4 new passes (search 200_ignore_malformed terms on _ignored, 350_point_in_time msearch, 630_ids_query in aggregation filter and highlight_query) |
| 2026-12-23 | time-based leaf sorter (4bf6c4c) | 2437 (93.9%): no regressions, 3 new passes (search 380_sort_segments_on_timestamp x3) |
| 2026-12-23 | geo_point in the fields option (2831689) | 2439 (94.0%): no regressions, 2 new passes (search 330_fetch_fields fetch geo_point, Test disable source) |
| 2026-12-23 | field aliases (7f9fb05) | 2441 (94.1%): no regressions, 2 new passes (search 110_field_collapsing on a field alias, 330_fetch_fields metadata fields) |
| 2026-12-23 | keyword ignore_above copies in binary doc values (41b247c) | 2443 (94.1%): no regressions, 2 new passes (mget 90_synthetic_source keyword with built-in normalizer, keyword with normalizer and skip store original value) |
| 2026-12-23 | date math in index names (80ce313) | 2446 (94.3%): no regressions, 3 new passes (indices.create 10_basic Create with alias containing date math, indices.update_aliases 10_basic Aliases with date math, search 80_indices_options Missing index date math with catch) |
| 2026-12-23 | date locales (d54b8e3) | 2447 (94.3%): no regressions, 1 new pass (search 180_locale_dependent_mapping Test Index and Search locale dependent mappings / dates) |
| 2026-12-23 | batched_reduce_size (c5de8e7) | 2449 (94.4%): no regressions, 2 new passes (search 120_batch_reduce_size batched_reduce_size 2 with 5 shards, batched_reduce_size lower limit) |
| 2026-12-23 | numeric formats (72312fd) | 2450 (94.4%): no regressions, 1 new pass (search 10_source_filtering docvalue_fields with explicit format) |
| 2026-12-23 | numeric formats in bucket keys and pipelines (20a4be0) | 2450 (94.4%): no regressions, no new passes (the aggregations module suite, outside this run, gains 14) |
| 2026-12-23 | queries on indexed match_only_text fields (f5ba377) | 2450 (94.4%): no regressions, no new passes (the mapper-extras module suite, outside this run, gains 11) |
| 2026-12-23 | match_only_text intervals, combined_fields and synthetic multi-fields (7397e39) | 2450 (94.4%): no regressions, no new passes (the mapper-extras module suite, outside this run, gains 8 more) |
| 2026-12-24 | knn queries in knn filters, nested scope of aggregation filters (807088e) | 2456 (94.6%): no regressions, 6 new passes (search.vectors/132_knn_filter_nested_levels in full; the mapper-extras module suite, outside this run, gains 3) |
| 2026-12-24 | match_only_text and text synthetic source copies (a014bf2) | 2456 (94.6%): no regressions, no new passes (the mapper-extras module suite, outside this run, gains 8: 62 of 143) |
| 2026-12-24 | search_as_you_type fields (0969b0c) | 2456 (94.6%): no regressions, no new passes (the mapper-extras module suite, outside this run, gains 79: 141 of 143) |
| 2026-12-24 | text index_prefixes and index_phrases (ab80232) | 2459 (94.8%): no regressions, 3 new passes (search/190_index_prefix_search, search/200_index_phrase_search) |
| 2026-12-24 | search.allow_expensive_queries (d7ec35c) | 2460 (94.8%): no regressions, 1 new pass (search/320_disallow_queries) |
| 2026-12-24 | geo_shape query on geo_point fields (f3e0e29) | 2465 (95.0%): no regressions, 5 new passes (search/390_doc_values_search geo shape, tsdb/130_position_fields geo shape intersects, within, disjoint and contains) |
| 2026-12-24 | geo_shape polygons split at the dateline (41dc1d0) | 2465 (95.0%): no regressions, no new passes |
| 2026-12-24 | X-elastic-product and date response headers (1da5dd9), first run without `--relax D-0003` | 2465 (95.0%): no regressions, no new passes; every response passed the product header check |
| 2026-12-24 | deprecation Warning headers (7fa3bcf) | 2468 (95.1%): no regressions, 3 new passes: the deprecated `local` parameter tests of `cluster.component_template/10_basic` and `indices.get_template/10_basic`, and `indices.rollover/30_max_size_condition` |
| 2026-12-24 | dot-prefix validation, duplicate dynamic template and deprecated pipeline warnings (0967b5c) | 2471 (95.2%): no regressions, 3 new passes: the duplicate dynamic template name warnings of `cluster.component_template/10_basic`, `indices.put_index_template/10_basic` and `indices.put_mapping/10_basic` |
| 2026-12-24 | index.priority, index expressions in cluster health (50cf4ba) | 2471 (95.2%): 3 new passes (`cluster.health/10_basic` with a closed index, `cluster.health/30_indices_options`, `indices.put_index_template/15_composition`), 3 regressions in `synonyms/90_synonyms_reloading_for_synset`: cluster health with no index resolved `_all` and warned about the system index `.synonyms-2`, which Elasticsearch's health handler may access; fixed in ee588f6 |
| 2026-12-24 | static index settings on closed indices and with reopen, GET /_features, handler system index access (ee588f6) | 2477 (95.5%): no regressions, 6 new passes: `features.get_features/10_basic`, the Get Features test of `features.reset_features/10_basic`, `indices.put_settings/20_update_non_dynamic_settings`, and the 3 `synonyms/90_synonyms_reloading_for_synset` tests back |
| 2026-12-24 | `POST /{index}/_delete_by_query`, task descriptions and status in the tasks API (7c0bb68) | 2477 (95.5%): no regressions, no new passes (the delete_by_query suites belong to modules/reindex, outside this count; run locally they pass 25 of 36) |
| 2026-12-24 | `POST /{index}/_update_by_query` without scripts, Script.parse(Object) errors (9bea192) | 2477 (95.5%): no regressions, no new passes (the update_by_query suites belong to modules/reindex; run locally they pass 28 of 58, the rest needing scripts, slices or rethrottling) |
| 2026-12-24 | `POST /_reindex` over a point in time, from local sources (29bc78f) | 2477 (95.5%): no regressions, no new passes (the reindex suites belong to modules/reindex; run locally they pass 57 of 108, the rest needing scripts, slices, rethrottling, stored task results or remote sources) |
| 2026-12-24 | scripts in `_update_by_query` and `_reindex`: the `ctx` map and its checked metadata (38879dc) | 2477 (95.5%): no regressions, no new passes (run locally, the update_by_query suites now pass 43 of 58 and the reindex suites 70 of 108; the rest need slices, rethrottling, stored task results, stored scripts or remote sources) |
| 2026-12-24 | scripts in the update API and bulk update items; the self-reference check on every script's source (d572061) | 2477 (95.5%): no regressions, no new passes (run locally, the lang-painless update suites 15_update, 16_update2 and 17_update_error pass 3 of 6, the rest needing stored scripts or the field API) |
| 2026-12-24 | slices in `_delete_by_query`, `_update_by_query` and `_reindex` (faa8866) | 2477 (95.5%): no regressions, no new passes (run locally, delete_by_query passes 27 of 36, update_by_query 45 of 58, reindex 73 of 108) |
| 2026-12-24 | `wait_for_completion=false` on `_delete_by_query`, `_update_by_query` and `_reindex`, task results stored in `.tasks`; refresh and flush read their indices options (aa57702) | 2477 (95.5%): no regressions, no new passes (run locally, delete_by_query passes 29 of 36, update_by_query 48 of 58, reindex 77 of 108) |
| 2026-12-24 | the rethrottle APIs (`POST /_reindex/{task_id}/_rethrottle` and its by-query forms) (9cbfe75) | 2477 (95.5%): no regressions, no new passes (run locally, delete_by_query passes 32 of 36, update_by_query 51 of 58, reindex 80 of 108) |
| 2026-12-25 | reindex from a remote cluster: version lookup, point in time or scroll by remote version, retries and the remote error shapes (90a940f) | 2477 (95.5%): no regressions, no new passes (run locally, delete_by_query passes 32 of 36, update_by_query 51 of 58, reindex 89 of 108) |
| 2026-12-25 | time_series_dimensions on flattened fields, routing_path naming runtime fields, hot threads parameters (f912482) | 2482 (95.6%): +5 (tsdb flattened dimensions and a runtime routing_path, the hot threads parameter errors), no regressions |
| 2026-12-25 | data stream templates: put, validated and simulated as for a backing index (f0d3337) | 2488 (95.9%): +6 (data stream lifecycles in index templates and their simulation), no regressions |
| 2026-12-25 | data streams: create, get and delete (720d0c4) | 2488 (95.9%): no regressions, no new passes (the main suite does not use the data stream APIs; the data streams module suite, outside the count, passes 22 of 176) |
| 2026-12-25 | writes to data streams (bba2ca9) | 2488 (95.9%): no regressions, no new passes (the data streams module suite, outside the count, passes 40 of 176) |
| 2026-12-25 | data stream rollover (bf24f7a) | 2488 (95.9%): no regressions, no new passes (the data streams module suite, outside the count, passes 47 of 177) |
| 2026-12-25 | lazy data stream rollover (3acc5b6) | 2488 (95.9%): no regressions, no new passes |
| 2026-12-25 | data stream options (c598927) | 2490 (96.0%): no regressions, 2 new passes (the failure store lifecycle's frozen_after refused in component and index templates) |
| 2026-12-25 | failure store indices (a193883) | 2490 (96.0%): no regressions, no new passes |
| 2026-12-25 | failure store redirection (edf0767) | 2490 (96.0%): no regressions, no new passes |
| 2026-12-25 | the failure store cluster setting and the tsid built while routing (30dc706) | 2490 (96.0%): no regressions, no new passes |
| 2026-12-25 | time_series data streams (4e82eff) | 2490 (96.0%): no regressions, no new passes |
| 2026-12-25 | data stream aliases (396b112) | 2490 (96.0%): no regressions, no new passes |
| 2026-12-25 | ingest processors (588ecd7) | 2490 (96.0%): no regressions, no new passes |
| 2026-12-25 | pass-through dimensions (c03f383) | 2490 (96.0%): no regressions, no new passes |
| 2026-12-25 | data stream stats and modify (7edc356) | 2490 (96.0%): no regressions, no new passes |
| 2026-12-25 | data stream lifecycle API (34bf375) | 2490 (96.0%): no regressions, no new passes |
| 2026-12-25 | data stream mappings API (18b57c4) | 2490 (96.0%): no regressions, no new passes |
| 2026-12-25 | migrate to data stream and verbose data streams (9fa3641) | 2490 (96.0%): no regressions, no new passes |
| 2026-12-25 | index disk usage API, remote info (13ffaef) | 2497 (96.2%): no regressions, 7 new passes (disk usage, its synthetic source cases, remote info) |
| 2026-12-25 | data stream settings API (656b4e8) | 2498 (96.3%): no regressions, 1 new pass (simulate index template with data stream overrides) |
| 2026-12-25 | REST API version 8 compatibility, small fixes (fc784c1) | 2506 (96.6%): no regressions, 8 new passes (the deprecated `local` parameter of three template APIs in v8 compatibility mode, snapshot stats in cluster stats, a filtered alias with a date_nanos range, two simulate ingest mapping validations through templates, aggregations by `_index_mode`) |
| 2026-12-26 | sampler, diversified_sampler and significant_terms aggregations (564d813) | 2507 (96.6%): no regressions, 1 new pass (sampler and significant_terms under typed_keys in a multisearch) |
| 2026-12-26 | significant_text aggregation (7dd2462) | 2507 (96.6%): no regressions, no new passes (its suites are outside the main count) |
| 2026-12-26 | top_hits aggregation (4629a90) | 2507 (96.6%): no regressions, no new passes (its suites are outside the main count) |
| 2026-12-26 | adjacency_matrix and rare_terms aggregations (0ef8b3d) | 2507 (96.6%): no regressions, no new passes (their suites are outside the main count) |
| 2026-12-26 | search preference, named time zones for date aggregations (dffdc83) | 2507 (96.6%): no regressions, no new passes (the time zone suites are outside the main count) |
| 2026-12-26 | the `time_zone` of the range and query_string queries (44921bc) | 2507 (96.6%): no regressions, no new passes |
| 2026-12-26 | the `matrix_stats` aggregation (5526f4a) | 2507 (96.6%): no regressions, no new passes (its suites are outside the main count) |
| 2026-12-26 | the `scripted_metric` aggregation (1acb82a) | 2507 (96.6%): no regressions, no new passes (its suites are outside the main count) |
| 2026-12-26 | stored scripts and the script info APIs (6e47c12) | 2509 (96.7%): no regressions, 2 new passes (scripts/20_get_script_context, scripts/25_get_script_languages) |
| 2026-12-26 | Painless map order and views (d21f82c) | 2509 (96.7%): no regressions, no new passes |
| 2026-12-26 | _termStats in score scripts (75c4ea8) | 2509 (96.7%): no regressions, no new passes |
| 2026-12-26 | Field API breadth and all-shards-failed errors (95ae578) | 2509 (96.7%): no regressions, no new passes |
| 2026-12-26 | Painless java.time values, StringBuilder, fetch failures on every shard (4d8c190) | 2509 (96.7%): no regressions, no new passes |
| 2026-12-26 | Painless IPAddress, ip doc values, runtime fields read from scripts (81f9d48) | 2509 (96.7%): no regressions, no new passes |
| 2026-12-26 | Painless geo_point values, GeoPoints doc values, geo_point runtime fields (802e5aa) | 2509 (96.7%): no regressions, no new passes |
| 2026-12-26 | Objects under runtime field paths mapped; Painless text and match_only_text doc values (ab60abb) | 2509 (96.7%): no regressions, no new passes |
| 2026-12-26 | Fetch-phase partial results, flattened fields and Float statics in Painless (acf9ccb) | 2509 (96.7%): no regressions, no new passes |
| 2026-12-26 | Search timeout and Painless script cancellation (86a79a9) | 2509 (96.7%): no regressions, no new passes |
| 2026-12-26 | Script query and `_script` sort (5ca1fd3) | 2509 (96.7%): no regressions, no new passes |
| 2026-12-26 | `terms_set` query (CoveringQuery) (75d46d2) | 2509 (96.7%): no regressions, no new passes |
| 2026-12-26 | Painless lambdas and the Augmentation methods that take them (0d3ddc4) | 2509 (96.7%): no regressions, no new passes |
| 2026-12-26 | The painless execute API (f7116f2) | 2510 (96.7%): no regressions, 1 new pass (tsdb/150_runtime_fields tsdb_execute_painless_api) |
| 2026-12-26 | Dense vectors in Painless scripts, primitive arrays and try/catch (08d62b2) | 2510 (96.7%): no regressions, no new passes (the work shows in the lang-painless module suites, which are outside this count) |
| 2026-12-26 | Scripts in the terms and numeric metric aggregations (2df23f1) | 2510 (96.7%): no regressions, no new passes (9 new passes in the lang-painless module suites, outside this count) |
| 2026-12-26 | The intervals script filter (e653aa7) | 2510 (96.7%): no regressions, no new passes (4 new passes in the lang-painless module suites, outside this count) |
| 2026-12-26 | Score script functions: randomScore, the geo and date decays (ce4a131) | 2510 (96.7%): no regressions, no new passes (4 new passes in the lang-painless module suites, outside this count) |
| 2026-12-26 | Functional interface methods on lambdas; highlighting through score queries (3862866) | 2510 (96.7%): no regressions, no new passes (2 new passes in the lang-painless module suites, outside this count) |
| 2026-12-26 | Binary doc values in scripts: BytesRef and ByteBuffer (56d0af8) | 2510 (96.7%): no regressions, no new passes (1 new pass in the lang-painless module suites, outside this count) |
| 2026-12-26 | Painless write field API in update scripts, fail-fast iterators (73ba38f) | 2510 (96.7%): no regressions, no new passes (2 new passes in the lang-painless module suites, outside this count) |
| 2026-12-26 | Composite runtime fields in searches (63a6002) | 2510 (96.7%): no regressions, no new passes (3 new passes in the lang-painless module suites, outside this count) |
| 2026-12-26 | Scripts read ColumNAR keyword doc values (150682f) | 2512 (96.8%): no regressions, 2 new passes (mapping/60_columnar_runtime_fields) |
| 2026-12-26 | Painless java.util.stream (2c9ce5a) | 2512 (96.8%): no regressions, no new passes (the 9 stream tests are in the painless module suite: 327/332) |
| 2026-12-26 | Lookup runtime fields (39ae3b2) | 2514 (96.9%): no regressions, 2 new passes (search/390_lookup_fields) |
| 2026-12-26 | include_unmapped with nested objects (fa705a9), index.query.parse.allow_unmapped_fields (0610877) | 2519 (97.1%): no regressions, 5 new passes (search/330_fetch_fields nested fields with ignored or unmapped subfields, and knn on a nonexistent field in search.vectors/40_knn_search, 40_knn_search_bfloat16 and 45_knn_search_byte) |
| 2026-12-26 | Painless regular expressions on the clean-room cr-java-regex engine (d60d9d0) | 2519 (97.1%): no regressions, no new passes (the main suites do not use regexes; the Painless module suite gains 95_script_cancellation replaceAll, 328/332) |
| 2026-12-26 | Painless String[] arrays, `splitOnToken` and `Pattern.split`; the measured case-insensitive rules of regex character classes (b2e3a56) | 2519 (97.1%): no regressions, no new passes (the main suites use neither; the work shows in Painless probes against the reference) |
| 2026-12-26 | `search.max_buckets`, counted in the final reduce of every bucket aggregation; `index.slice.enabled` and the `_slice` routes answered as a release build answers them (bbcae06) | 2519 (97.1%): no regressions, no new passes (the 6 slice tests stay failing by design: the reference enables the slice indexing feature flag, a release build does not); the aggregations module suite, outside this run, gains 3 (546 to 549 of 641) |
| 2026-12-26 | Partial results for shards that fail their query phase, with `search.default_allow_partial_results` honoured and "Partial shards failure" without partial results (3eb570e) | 2519 (97.1%): no regressions, no new passes (the main suites' partial-results tests already passed through the fetch phase); the aggregations module suite, outside this run, gains 4 (549 to 553 of 641) |
| 2026-12-26 | YAML responses (`format=yaml`, `Accept: application/yaml`), written as the reference's YAML generator writes them (b769c61) | 2521 (97.1%): +2 (cat.aliases/20_headers and get/50_with_headers, their responses read as YAML), no regressions |
| 2026-12-26 | The auto_date_histogram aggregation (79e0740) | 2521 (97.1%): no change, no regressions; the work shows in the aggregations module suite, 556/641 (+3: its tests but the one that profiles) |
| 2026-12-26 | The variable_width_histogram aggregation (41c261a) | 2521 (97.1%): no change, no regressions; the work shows in the aggregations module suite, 560/641 (+4: all its tests) |
| 2026-12-26 | The random_sampler aggregation, and aggregations and sorts on _ignored (0cc3f6a) | 2521 (97.1%): no change, no regressions; the work shows in the aggregations module suite, 571/641 (+11: all random_sampler tests and all ignored_metadata_field tests) |
| 2026-12-26 | The time_series aggregation (ffbfac7) | 2521 (97.1%): no change, no regressions; the work shows in the aggregations module suite, 583/641 (+12: every time_series test but its profile) |
| 2026-12-26 | The capabilities API (4e30935) | 2522 (97.2%): +1 (capabilities/10_basic), no regressions |
| 2026-12-26 | vectordb creation and dense_vector defaults, terms over long and double, columnar ignore_above in fields and the intervals refusal order (f968d62) | 2526 (97.3%): +4 (270_vectordb_document 2, 610_columnar_ignore_above, 398_columnar_text_without_terms), no regressions; the aggregations module suite 584/641 (+1: Mixing longs and doubles) |
| 2026-12-26 | histograms over range fields and with missing, top_hits under a nested aggregation, MovingFunctions in the painless execute API (77b2562) | 2526 (97.3%): no change in the main suite, no regressions; the aggregations module suite 593/641 (+9: range histograms 4, histogram missing, MovingFunctions, top_hits under nested 3) |
| 2026-12-26 | system index creation, forcemerge tasks, field caps runtime fields, open-index restore, intervals on text without positions, the nodes info aggregations registry, vectors in a forced synthetic source (758a301) | 2535 (97.7%): no regressions, 9 new passes (field_caps runtime fields, forcemerge with wait_for_completion, resolve index and resolve cluster of a system index, nodes.info 40_aggs, intervals any_of over text without positions, the MMR retriever's diversification field refusal, bit vectors under synthetic source, restore over an open index) |
| 2026-12-26 | the lowercase, uppercase, trim, urldecode, bytes, gsub, split, join, sort, append, remove, rename, dissect and drop ingest processors, dropped documents answered as noops (0dca52a) | 2535 (97.7%): no change in the main suite, no regressions; the ingest-common module suite 71/193 (+28 from 43: the string processors, split, join, sort, append, remove, rename, dissect and drop) |
| 2026-12-26 | the ingest script processor, conditional processors (`if`), pipelines on bulk update upserts, java.util.Collections in Painless (1f30d1b) | 2535 (97.7%): no change in the main suite, no regressions; the ingest-common module suite 95/193 (+24 from 71: the script processor 7, conditionals 5, the drop and fail processors on bulk upserts 2, default and final pipelines on upserts 2, the Write Fields API, append edge cases 3, set with Mustache edge cases, two-stage reroute, `_ingest` written by a script, the unmodifiable field iterator) |
| 2026-12-27 | the simulate pipeline API, plain and verbose (02e0913) | 2535 (97.7%): no change in the main suite, no regressions; the ingest-common module suite 121/193 (+26 from 95: the simulate tests of 90_simulate, 430_underscore_ingest_behavior and 210_pipeline_processor) |
| 2026-12-27 | the convert, json, csv, kv, uri_parts, dot_expander, terminate and foreach ingest processors, Processors.json, jsonLenient and uriParts in scripts (65ab39d) | 2535 (97.7%): no change in the main suite, no regressions; the ingest-common module suite 148/193 (+27 from 121: 130_escape_dot, 140_json, 150_kv, 250_csv, 320_uri_parts, 330_terminate, 360_append_allow_duplicates, 80_foreach, and json, uri_parts and the verbose exception case in 190_script_processor, 430_underscore_ingest_behavior and 90_simulate) |
| 2026-12-27 | the date, date_index_name, community_id and recover_failure_document ingest processors, keySet, values, entrySet, putAll and copies of ctx in ingest scripts (9da4a85) | 2535 (97.7%): no change in the main suite, no regressions; the ingest-common module suite 161/193 (+13 from 148: 30_date_processor, 100_date_index_name_processor, 350_recover_failure_document_processor, 50_on_failure, the community_id script test of 190_script_processor, two ctx tests of 430_underscore_ingest_behavior and the bulk update with a pipeline of 70_bulk) |
| 2026-12-27 | the user_agent, fingerprint and network_direction ingest processors (55b5666) | 2535 (97.7%): no change in the main suite, no regressions; the ingest-common module suite 163/193 (+2 from 161: both tests of 400_useragent_processor) |
| 2026-12-27 | search templates (search, render, multi-search) and the Mustache template engine (5b19ae8) | 2535 (97.7%): no change in the main suite, no regressions; the lang_mustache module suite 20/21 (all but the nodes info modules list of 10_basic); the ingest-common module suite 164/193 (+1 from 163: the mustache sections of 270_set_processor) |
| 2026-12-27 | the grok ingest processor and a clean-room engine for its Oniguruma regex syntax (955206c) | 2535 (97.7%): no change in the main suite, no regressions; the ingest-common module suite 172/193 (+8 from 164: all of 120_grok) |
| 2026-12-27 | the mapping and pattern_replace char filters, with offsets mapped back to the original text (91d489d) | 2535 (97.7%): no change in the main suite, no regressions; the analysis-common module suite 25/131 (first run) |
| 2026-12-27 | the html_strip char filter and ingest processor, ported from Lucene's HTML scanner (4653733) | 2535 (97.7%): no change in the main suite, no regressions; the analysis-common module suite 26/131 (+1), ingest-common 173/193 (+1) |
| 2026-12-27 | 24 more token filters of analysis-common, language normalizers among them (98ec219) | 2535 (97.7%): no change in the main suite, no regressions; the analysis-common module suite 52/131 (+26) |
| 2026-12-27 | the analysis-common tokenizers and the classic filter, on a JFlex scanner shared with the standard tokenizer (23f2b70) | 2535 (97.7%): no change in the main suite, no regressions; the analysis-common module suite 61/131 (+9) |
| 2026-12-27 | the 30 Snowball stemmers, translated from Lucene's generated Java, with the snowball and stemmer token filters (b4cfeb4) | 2535 (97.7%): no change in the main suite, no regressions; the analysis-common module suite 63/131 (+2) |
| 2026-12-27 | language analyzers for 16 languages on the Snowball stemmers, the snowball, fingerprint, pattern and chinese analyzers, every named stop word set (cccdb3a) | 2535 (97.7%): no change in the main suite, no regressions; the analysis-common module suite 83/131 (+20) |
| 2026-12-27 | Lucene's own stemmers (light, minimal, KStem, RSLP and others for 33 stemmer languages), the stem filters and the 17 remaining stemming language analyzers, with Elasticsearch's deprecation warnings for the removed stemmers (4be73b8) | 2535 (97.7%): no change in the main suite, no regressions; the analysis-common module suite 111/131 (+28) |
| 2026-12-27 | the word delimiter, CJK bigram, common grams, flatten graph, min hash and dictionary decompounder filters, the cjk analyzer, stemmer_override and keyword_repeat (27c757c) | 2535 (97.7%): no change in the main suite, no regressions; the analysis-common module suite 120/131 (+9) |
| 2026-12-27 | the multiplexer filter, on a port of Lucene's ConditionalTokenFilter (ca5f30f) | 2535 (97.7%): no change in the main suite, no regressions; the analysis-common module suite 121/131 (+1) |
| 2026-12-27 | the condition and predicate_token_filter filters, on a painless analysis script context (a7a35ff) | 2535 (97.7%): no change in the main suite, no regressions; the analysis-common module suite 125/131 (+4) |
| 2026-12-27 | the delimited_payload filter, with payloads in the postings and term vectors (3d8a143) | 2535 (97.7%): no change in the main suite, no regressions; the analysis-common module suite 126/131 (+1) |
| 2026-12-27 | the nodes info API lists the modules whose features the node serves (e49b073) | 2535 (97.7%): no change in the main suite, no regressions; the analysis-common module suite 127/131 (+1) |
| 2026-12-27 | e6856d8, whose commit left out the changed files of grok and dissect in runtime field scripts (added in 44bc0b9): the run measured the code before them | 2535 (97.7%): no change in the main suite, no regressions; the runtime-fields-common module suite 114/248 (+26 from 88, first measured) was measured on the uncommitted working tree that 44bc0b9 commits |
| 2026-12-27 | c55c6fe: grok and dissect in runtime field scripts (44bc0b9), runtime fields in aggregations, sorts and docvalue_fields | 2535 (97.7%): no change in the main suite, no regressions; the runtime-fields-common module suite 172/248 (+58 from 114) |
| 2026-12-27 | db38de6: geo_point runtime fields in geo queries, the geo_distance sort and fetch, distance_feature on runtime fields, params._fields in scripts | 2535 (97.7%): no change in the main suite, no regressions; the runtime-fields-common module suite 201/248 (+29 from 172) |
| 2026-12-27 | c4ba8df: index-time field scripts (the script mapping parameter) | 2535 (97.7%): no change in the main suite, no regressions; the runtime-fields-common module suite 243/248 (+42 from 201) |
| 2026-12-27 | 5996e5e: runtime fields in highlighting, simple_query_string and fuzzy queries, and over synthetic source | 2535 (97.7%): no change in the main suite, no regressions; the runtime-fields-common module suite 248/248 (+5 from 243) |
| 2026-12-27 | b2c158a: geo_point multi-fields, the en-US date locale, the flexible ingest field access pattern | 2536 (97.7%): +1 (the completion suggester on a geo_point subfield), no regressions; the ingest-common module suite 179/193 (+6 from 173) |
| 2026-12-27 | 922fb58: the ranking evaluation API, the version script sort, metadata getNow, the pipelines of a lazily rolled-over data stream | 2536 (97.7%): no change, no regressions; module suites: rank-eval 8/8 (new), lang-painless 332/332 (+4), ingest-common 182/193 (+3) |
| 2026-12-27 | 2eab656: the field name length limit; the runner parses flow mappings that run a key into a value | 2541 of 2600 (97.7%): +5, the tests of index/100_field_name_length_limit, which now parses (the total runs 2,600 from here); no regressions |
| 2026-12-27 | d5995a0: the normalize_for_stream processor of ingest-otel | 2541 of 2600 (97.7%): no change (its suite is a module suite, 13 of 13 there); no regressions |
| 2026-12-27 | 680bbd5: the streams APIs with their write checks (streams), the reindex management APIs (reindex-management) | 2541 of 2600 (97.7%): no change (their suites are module suites: streams 19 of 25, the 6 others failing against Elasticsearch too; reindex-management 11 of 11); no regressions |
| 2026-12-27 | 764fb59: the join field of parent-join with its parent id fields (modules-parent-join) | 2541 of 2600 (97.7%): no change (its suite is a module suite: 6 of 27 so far, the queries, inner hits and aggregations still to come; first given as 6 of 24, miscounted); no regressions |
| 2026-12-27 | fdc37cd: the parent_id, has_child and has_parent queries and the children and parent aggregations (modules-parent-join), sub-aggregations of single-bucket aggregations in AggregatorsReducer order | 2541 of 2600 (97.7%): no change (the parent-join module suite went from 6 to 18 of 27; first given as 15 of 24, miscounted); no regressions |
| 2026-12-27 | 6b0f0c4: the inner hits of has_child and has_parent queries (modules-parent-join) | 2541 of 2600 (97.7%): no change (the parent-join module suite went from 18 to 23 of 27); no regressions |
| 2026-12-27 | 05f5250: Lucene expressions and the expression script engine (modules-lang-expression), the lang-expression and parent-join modules in nodes info | 2541 of 2600 (97.7%): no change (the lang-expression module suite passes 3 of 3); no regressions |
| 2026-12-27 | b2ffddd: the bitmap module (modules-bitmap): the bitmap_terms query and the roaring_bitmap aggregation over a clean-room Roaring bitmap codec, integer and long index_terms; the runner trims the pattern of a catch regex (2e7521e) | 2542 of 2600 (97.8%): +1, indices.put_alias/10_basic/Throw exception for unknown token (the runner fix); the bitmap module suite passes 14 of 14; no regressions |
| 2026-12-27 | d8fd37c: the percolator module (modules-percolator): the percolator field with its stored query serialized as the transport layer writes it, the percolate query, the matched slot and named query fields (58d81de) | 2542 of 2600 (97.8%): no change (the percolator module suite passes 6 of 6); no regressions |
| 2026-12-27 | bf147a6: the percolator's QueryAnalyzer (modules-percolator): a stored query's extracted terms, ranges, minimum should match, extraction result and field name indexed as Elasticsearch indexes them, checked on 72 stored queries | 2542 of 2600 (97.8%): no change (the percolator module suite passes 6 of 6); no regressions |
| 2026-12-27 | 1f3e78c: six more percolator stored-query builders (match_phrase_prefix, match_bool_prefix, multi_match, simple_query_string, combined_fields, fuzzy) stored and analyzed as Elasticsearch does them; the percolate context takes every field as present | 2542 of 2600 (97.8%): no change (the percolator module suite passes 6 of 6); no regressions |
| 2026-12-27 | bb12984: the boosting query, scored, explained and parsed as Elasticsearch does it (FunctionScoreQuery.boostByQuery) | 2542 of 2600 (97.8%): no change; no regressions |
| 2026-12-27 | 01a17cc: the wrapper query, its base64 source parsed as a query of its own (JSON or Smile) as Elasticsearch rewrites it | 2542 of 2600 (97.8%): no change; no regressions |
| 2026-12-27 | 24c1a79, 083e735: the random_sampling query; percolator stored span queries, with the failure Elasticsearch gives for a named span clause | 2542 of 2600 (97.8%): no change; no regressions |
| 2026-12-27 | 200a814: percolator stored script, terms_set and distance_feature queries; mustache scripts refused in query, sort, field, aggregation and runtime field contexts as Elasticsearch refuses them | 2542 of 2600 (97.8%): no change; no regressions |
| 2026-12-27 | ad211f7: percolator stored function_score queries; named stored queries wrapped as the percolate context wraps them, so their extraction is never verified | 2542 of 2600 (97.8%): no change; no regressions |
| 2026-12-27 | 08d8712: percolator stored script_score, random_sampling and rank_feature queries; the analysis of the rewritten builder; rank features of one percolated document read as MemoryIndex reads them | 2542 of 2600 (97.8%): no change; no regressions |
| 2026-12-27 | bb7d059: percolator stored geo_bounding_box, geo_distance and geo_shape queries, written as Elasticsearch writes them; a geo IndexOrDocValuesQuery visited as Lucene visits it | 2542 of 2600 (97.8%): no change; no regressions |
| 2026-12-27 | e3948ff: percolator stored parent_id and bitmap_terms queries; a bitmap_terms query over an unmapped field fails as getFieldType fails it | 2542 of 2600 (97.8%): no change; no regressions |
| 2026-12-27 | 75ae8be: percolator stored intervals queries, analyzed over their IntervalsSource tree as Lucene visits it; a fuzzy rule's automaton compiled without simplify | 2542 of 2600 (97.8%): no change; no regressions |
| 2026-12-27 | c80b0cf: percolator stored more_like_this queries of like and unlike texts | 2542 of 2600 (97.8%): no change; no regressions |
| 2026-12-27 | a11cdfd: percolate highlighting of percolated documents | 2542 of 2600 (97.8%): no change; no regressions |
| 2026-12-27 | fb682cf: explanations of percolate queries | 2542 of 2600 (97.8%): no change; no regressions |
| 2026-12-27 | 4e0b756: the percolate query's candidate query | 2542 of 2600 (97.8%): no change; no regressions |
| 2026-12-27 | e401a6a: percolator queries reading unmapped fields as text | 2542 of 2600 (97.8%): no change; no regressions |
| 2026-12-28 | beff98f: percolator queries with terms lookups and indexed shapes | 2542 of 2600 (97.8%): no change; no regressions |
| 2026-12-28 | 91dbabe: more_like_this of documents in percolator queries | 2542 of 2600 (97.8%): no change; no regressions |
| 2026-12-28 | f2cb466: automaton queries printed as their classes print them | 2542 of 2600 (97.8%): no change; no regressions |
| 2026-12-28 | 24a9a84: aggregation profiles for terms, histogram, the metrics, cardinality and the single-bucket aggregations | 2542 of 2600 (97.8%): no change; no regressions (the profile tests are in the aggregations module's suite: 593 to 608 of 641) |
| 2026-12-28 | 9cd1ae8: date_histogram and auto_date_histogram profiles | 2542 of 2600 (97.8%): no change; no regressions (in the aggregations module's suite 608 to 611 of 641) |
| 2026-12-28 | 38e164a: the search.aggs.rewrite_to_filter_by_filter cluster setting | 2542 of 2600 (97.8%): no change; no regressions (in the aggregations module's suite 611 to 614 of 641) |
| 2026-12-28 | 0590017: filter and filters aggregation profiles | 2542 of 2600 (97.8%): no change; no regressions (in the aggregations module's suite 614 to 616 of 641) |
| 2026-12-28 | aa401ea: range, date_range and geo_distance aggregation profiles | 2542 of 2600 (97.8%): no change; no regressions (the aggregations module's suite unchanged at 616 of 641) |
| 2026-12-28 | 8c3d506: deferred terms sub-aggregators' leaf collectors | 2542 of 2600 (97.8%): no change; no regressions (the aggregations module's suite unchanged at 616 of 641) |
| 2026-12-28 | 93bd12b: geo grid, ip_prefix, ip_range, rare_terms, variable_width_histogram and adjacency_matrix profiles | 2542 of 2600 (97.8%): no change; no regressions (the aggregations module's suite unchanged at 616 of 641) |
| 2026-12-28 | 8201a0b: diversified_sampler profiles | 2542 of 2600 (97.8%): no change; no regressions (the aggregations module's suite unchanged at 616 of 641) |
| 2026-12-28 | 9fc82a5: a counted search's main query profiled with the scorer its aggregations collect through | 2542 of 2600 (97.8%): no change; no regressions (the aggregations module's suite unchanged at 616 of 641) |
| 2026-12-28 | 10cea9c: significant_text profiles, with the significance background counts in the query profile | 2542 of 2600 (97.8%): no change; no regressions (the aggregations module's suite 617 of 641: its significant_text profile test passes) |
| 2026-12-28 | 9ba2488: top_hits profiles, with each bucket's fetch profile and the scores the aggregators read | 2542 of 2600 (97.8%): no change; no regressions (the aggregations module's suite unchanged at 617 of 641) |
| 2026-12-28 | 20b4997: dense_vector in the columnar modes and the vectordb_columnar mode | 2545 of 2600 (97.9%): no regressions, 3 new passes (`search.vectors/280_vectordb_columnar_index_mode`, all three); flushed and merged vectordb_columnar segments byte-equal to the reference node's but for .si |
| 2026-12-28 | 16bbdc1: field usage statistics | 2548 of 2600 (98.0%): no regressions, 3 new passes (`indices.stats/60_field_usage`, both, and `search.vectors/50_dense_vector_field_usage`); 60 skipped, 52 failing |
| 2026-12-28 | eb30bfb: logsdb routing on sort fields, automaton scorer cost | 2550 of 2600 (98.1%): no regressions, 2 new passes (`logsdb/10_settings` routing path with routing on sort fields, `search.vectors/130_knn_query_nested_search` non-term filter); 60 skipped, 50 failing |
| 2026-12-28 | 8360df4: nested objects and sparse_vector in the columnar modes | 2556 of 2600 (98.3%): no regressions, 6 new passes (`mapping/41_doc_values_nullability` per nested instance, `search.vectors/241_source_columnar_stored_vectors`, all five); 60 skipped, 44 failing |
| 2026-12-28 | bc4669b: indices whose primaries are unassigned | 2560 of 2600 (98.5%): no regressions, 4 new passes (`health/30_shards_availability` red under index allocation enable none, `synonyms/110_synonyms_invalid` x3 failing shard starts with lenient false); 60 skipped, 40 failing |
| 2026-12-28 | fdc9d8e: snapshots and restores of data streams | 2561 of 2600 (98.5%): no regressions, 1 new pass (`snapshot.restore/11_restore_over_existing_data_stream`); 60 skipped, 39 failing |
| 2026-12-28 | de1362d: action.auto_create_index as a dynamic cluster setting; bit vectors in scripts | 2561 of 2600 (98.5%): no change; no regressions (in module suites: reindex `25_no_auto_create` 3 new passes, lang-painless `146_dense_vector_bit_basic` 9 new passes, 342 of 342) |
| 2026-12-28 | 65bbcfb: past time series backing indices | 2561 of 2600 (98.5%): no change; no regressions (in module suites: data-streams `300_past_tsdb_indexing` 3 new passes, 158 of 176) |
| 2026-12-28 | f3a95c5: profiling of has_child and has_parent queries | 2561 of 2600 (98.5%): no change; no regressions (in module suites: parent-join `30_inner_hits/profile fetch` 1 new pass, 24 of 24) |
| 2026-12-28 | 1fbc972: analysis files from the config directory, the type_as_payload filter | 2561 of 2600 (98.5%): no change; no regressions (in module suites: analysis-common `40_token_filters/stemmer_override file access` and `termvectors/10_payloads` 2 new passes, 156 of 161) |
| 2026-12-28 | d1f3491: user agent regex files from the config directory | 2561 of 2600 (98.5%): no change; no regressions (in module suites: ingest-common `410_useragent_custom_regex` and `420_useragent_custom_regex_legacy` 2 new passes, 184 of 193) |
| 2026-12-28 | 8d0bb37: the node's elasticsearch.yml | 2561 of 2600 (98.5%): no change; no regressions |
| 2026-12-28 | d3ea1f8: completion inputs analyzed into a token graph, match_phrase_prefix in validate_query explanations | 2561 of 2600 (98.5%): no change; no regressions (in module suites: analysis-common `search.suggest/30_synonyms` and `indices/validate_query/10_synonyms` 2 new passes, 158 of 161) |
| 2026-12-28 | 15ca518: the node.processors setting (cz started with `-Enode.processors=2`, as the reference node); b666039: the test runner passes over a null field of a do section | 2562 of 2600 (98.5%): `cat.nodes/10_basic` available_processors 1 new pass; no regressions (in module suites: analysis-common `search.query/50_queries_with_synonyms` 3 new passes, 161 of 164) |
| 2026-12-28 | 480561e: the percolator and user-agent modules in nodes info; acc81d4: java.math.BigInteger in Painless (cr-java-math), source integers beyond a long passed to scripts as BigInteger values | 2562 of 2600 (98.5%): no change; no regressions (in module suites: user-agent 1 new pass, 1 of 1; ingest-common 270_set_processor BigInteger 1 new pass, 185 of 193) |
| 2026-12-28 | 344ad89: java.math.BigDecimal, MathContext and RoundingMode in Painless; 5cb22f3: the raw source a response embeds copied token by token under filter_path and pretty | 2562 of 2600 (98.5%): no change; no regressions (differential checks against the reference node: BigDecimal scripts in ingest simulate and update, GET, _source, _mget and _search under filter_path and pretty) |
| 2026-12-28 | d4721a8: the HTTP server bound from http.* and network.* settings on the machine's interfaces (cr-java-net, a clean-room java.net crate) | 2562 of 2600 (98.5%): no change; no regressions (checked by hand on this machine: the default `_local_` binding, publish_port, `localhost`, wildcard publish address, a taken port, multicast and unknown-interface refusals, `_site_`) |
| 2026-12-28 | 0744ac4, 4a91b26: the registered_domain ingest processor (the public suffix list Elasticsearch bundles, IDN.toUnicode in cr-java-net) and the hdr method of percentiles and percentile_ranks (a port of HdrHistogram 2.1.9) | 2564 of 2600 (98.6%): +2, the two hdr tests of tsdb/120_counter_fields; no regressions (module suites against a node built from the same code: ingest-common 390_registered_domain 8 of 8, the aggregations module's hdr tests 17 of 17; differential checks against Elasticsearch of hdr percentiles and ranks at 0 to 5 digits and of about 36 registered_domain cases matched, apart from the parse-location prefix of D-0001) |
| 2026-12-28 | 0004666: plugins loaded from path.home (descriptors read as Elasticsearch reads them, the Properties format in cr-java-util, a clean-room java.util crate), and the mapper-size plugin | 2564 of 2600 (98.6%): no change; no regressions (the plugin suite against a node with mapper-size installed: mapper_size 1 of 1; checked by hand: _cat/plugins, the plugins of _nodes, `_size` through get, stored_fields, fields, docvalue_fields, sort, query, aggregation, field_caps and mapping merges, and the plugin command's install, list and remove) |
| 2026-12-28 | 6d8ac62: the mapper-murmur3 plugin (the murmur3 field type: hashes as doc values, its queries refused as Elasticsearch refuses them, the Painless field API's Murmur3DocValueField) | 2564 of 2600 (98.6%): no change; no regressions (the plugin suite against a node with mapper-murmur3 installed: mapper_murmur3 5 of 5; checked by hand: term, terms, match and range refusals, exists, terms and cardinality aggregations, stored_fields with store, field_caps, unknown index and doc_values parameters) |
| 2026-12-28 | 26a200e: index.store.type accepted and checked as IndexModule.getDirectoryFactory checks it, and the store-smb plugin | 2564 of 2600 (98.6%): no change; no regressions (the plugin suites against a node with the plugins installed: store_smb 2 of 2, mapper_size 1 of 1, mapper_murmur3 5 of 5; unknown store types at creation, on a closed index and in a composable template give the errors Elasticsearch gives, checked against it) |
| 2026-12-28 | 8906aa0: the mapper-annotated-text plugin (the annotated_text field type and the annotated highlighter), and a clean-room java.net URL codec the ingest urldecode processor now shares | 2564 of 2600 (98.6%): no change; no regressions (the plugin suites against a node with the plugins installed: mapper_annotatedtext 15 of 15, mapper_size 1 of 1, mapper_murmur3 5 of 5, store_smb 2 of 2; checked by hand: markup failures at indexing, single and in bulk, fail as Elasticsearch's engine fails them; _analyze positions and types, highlighting with the html encoder, match_phrase on an annotation, term vectors, field_caps; the urldecode processor's failures checked against Elasticsearch) |
| 2026-12-28 | af34d3e: the analysis-smartcn plugin, with Lucene's Smart Chinese segmenter ported (the smartcn analyzer, the smartcn_tokenizer and smartcn_stop) | 2564 of 2600 (98.6%): no change; no regressions (the plugin suite against a node with the plugin installed: analysis_smartcn 3 of 3; a differential test of 1551 generated Chinese values against Lucene's own classes: the smartcn_tokenizer and smartcn analyzer streams identical; without the plugin, its names fail as Elasticsearch fails them) |
| 2026-12-28 | aa44c9c: the analysis-nori plugin, with Lucene's Korean tokenizer and its dictionary ported (the nori analyzer, the nori_tokenizer, nori_part_of_speech, nori_readingform and nori_number) | 2564 of 2600 (98.6%): no change; no regressions (the plugin suite against a node with the plugin installed: analysis_nori 7 of 7, analysis_smartcn still 3 of 3; a differential test against Lucene's own nori classes, over two generated Korean corpora in ten tokenizer and filter configurations plus long inputs: the token streams and their attributes identical) |
| 2026-12-28 | cac285b: the node's keystore (elasticsearch.keystore) in Elasticsearch's format, bootstrapped at the node's start, and the reload secure settings API; a clean-room jdk-io spec and crate for the JDK's data streams, PBKDF2 and AES/GCM conventions | 2565 of 2600 (98.7%): +1 (nodes.reload_secure_settings wrong password); no regressions. The YAML target now runs with a path.home whose config directory holds its keystore, as every Elasticsearch node has; keystores written by Elasticsearch's elasticsearch-keystore tool, with and without a password, are read, and the tool reads this node's |
| 2026-12-28 | 0fef953: the transport layer (crate es-transport): its port bound from the transport settings, the message framing, the TCP handshake with Elasticsearch's version negotiation, keep-alive pings, and the nodes info `transport` section | 2567 of 2600 (98.7%): +2 (nodes.info 20_transport "node_info test profile is empty" and 50_metrics "transport metric"); no regressions. The YAML target now binds its transport port explicitly (transport.port 9411), away from the default range |
| 2026-12-28 | adaf789: TransportService's handshake (the DiscoveryNode wire form) and the nodes stats `transport` section with per-action statistics; an Elasticsearch node connects to this one as a proxy-mode remote cluster | 2569 of 2600 (98.8%): +2 (nodes.stats 60_transport_stats "Transport stats" and "Transport handling time histogram"); no regressions |
| 2026-12-28 | 09a56a0: the nodes' cluster state over the transport protocol (cluster:monitor/state for the nodes alone); an Elasticsearch node connects to this one as a sniff-mode remote cluster | 2569 of 2600 (98.8%): unchanged, no regressions (the remaining remote cluster test needs this node's own remote cluster connections and cross-cluster search) |
| 2026-12-28 | e6f96d2: the node's own remote cluster connections (sniff and proxy mode, from the cluster settings and the node settings, with the settings' validation) and `_remote/info` | 2569 of 2600 (98.8%): unchanged, no regressions (cluster.stats 30_ccs_stats "search" also needs cross-cluster search and its statistics) |
| 2026-12-28 | 302d92b: cross-cluster search with this node as the remote cluster (an Elasticsearch coordinator searches it: score-ordered searches, a subset of queries and fetch options, its shard failures on the wire) | 2569 of 2600 (98.8%): unchanged, no regressions (the coordinator side and the cross-cluster search statistics come next) |
| 2026-12-28 | c17b807: cross-cluster search with this node as the coordinator (`cluster:index` expressions grouped by cluster, each remote cluster searched over the transport protocol, the responses merged, `_clusters` rendered) | 2569 of 2600 (98.8%): unchanged, no regressions (cluster.stats 30_ccs_stats "search" now gets past its cross-cluster search and fails on `include_remotes`, which comes next) |
| 2026-12-28 | 9ea57f7: cross-cluster search telemetry under `ccs._search` of `GET /_cluster/stats`, and `include_remotes` over cluster:monitor/stats/remote (answered by this node too) | 2569 of 2600 (98.8%): unchanged, no regressions (cluster.stats 30_ccs_stats "search" now fails only on `max_heap_in_bytes`, which is 0 without a JVM, D-0054) |
| 2026-12-28 | b752b96: the master's cluster-state update queue (each update a task, timed as MasterService times it) and the node stats `discovery` section | 2572 of 2600 (98.9%): +3, no regressions (nodes.stats 30_discovery: discovery, timing and serialization stats; the applier stats test still fails, its first recording having no time here, D-0139) |
| 2026-12-29 | e45e9cb: the wire forms of index metadata, the routing table and cluster blocks | 2572 of 2600 (98.9%): no change, the transport layer is outside the YAML suite |
| 2026-12-29 | a5a7216: the whole cluster metadata on the wire (cluster settings, templates, index graveyard, ingest, scripts, repositories, data streams) | 2572 of 2600 (98.9%): no change, the transport layer is outside the YAML suite |
| 2026-12-29 | efbc989: nodes join this node as their master and follow the states it publishes (peers discovery, joins, publication, leader and follower checks) | 2572 of 2600 (98.9%): no change, the transport layer is outside the YAML suite |
| 2026-12-29 | 4f3c11d: the master node actions joined nodes forward (cluster health, index creation and deletion, mapping and settings updates), the REST handlers they share factored out | 2572 of 2600 (98.9%): no change, no regressions |
| 2026-12-29 | 25ef42a: node statistics, shard-level gets, multi gets, bulks and refreshes for joined nodes, compressed transport messages read | 2572 of 2600 (98.9%): no change, no regressions |
| 2026-12-29 | 31c149b: updates for joined nodes, and the batched query, fetch and free context phases of their searches, plain Java exceptions written with their own codes | 2572 of 2600 (98.9%): no change, no regressions |
| 2026-12-29 | c385b65: field and score sorts and the can-match phase for joined nodes' searches | 2572 of 2600 (98.9%): no change, no regressions |
| 2026-12-30 | 0b3b2ba: the jvm section of node info and stats from this process's own figures, retention lease expiry by the primary's view of its copies | 2575 of 2600 (99.0%): +3 (nodes.info jvm metric, nodes.stats response filtering, cluster.stats ccs stats), no regressions |
| 2026-12-31 | b604529: the indexing memory controller, cluster setting defaults | 2578 of 2600 (99.2%): +3 (cluster.put_settings default settings, nodes.info _all and indices metrics), no regressions |
| 2026-12-31 | include_defaults on the get field mapping API, its internal mappers | 2579 of 2600 (99.2%): +1 (indices.get_field_mapping include_defaults), no regressions |
| 2027-01-02 | slice indexing: slice-enabled indices, `_slice` on the document APIs, search, count, msearch and point in time searches (the node runs with the slice_indexing feature flag, as the reference does) | 2585 of 2600 (99.4%): +6 (index/120_slice, search/351_point_in_time_slice), no regressions |

The first two runs were depressed by a cz bug: at test 1,375
(`search/160_exists_query`) a refresh panicked on a text field holding
only an empty string, the locks it held stayed poisoned, and the 1,259
failing tests after it answered 500. In the third run, 2,374 of the 2,414
failures start at a step cz answers with an explicit
`feature_not_supported` or `unsupported_query_exception`. Top causes:
unsupported field types (685; `dense_vector` 395, `ip` 82, `nested` 56,
`completion` 45, ...),
`index.mode` (176), `index.mapping.source.mode` (164), more than one shard
(144+), nodes info, synonyms, cluster state, close index, snapshot
repositories, index templates, custom date `format`s in mappings,
multi-index `_search`, put mapping. 28 fail an assertion and 12 at another
error.

After the multi-shard slice the first failures are: unsupported field
types (704; `dense_vector` 399, `ip` 82, `nested` 69, `completion` 46,
`match_only_text` 20, `geo_point` 18), APIs not served (686; nodes info 63,
synonyms 61, cluster state 59, close index 51, snapshot repositories 45,
index templates 41, put mapping 31, index stats 30), and index settings
(556; `index.mode` 226, `index.mapping.source.mode` 164,
`index.mapping.synthetic_id` 36, `index.number_of_routing_shards` 27,
`index.auto_expand_replicas` 17). Run with
`-Eaction.destructive_requires_name=false` on the cz node, as the suite's
test cluster sets it: without it every wipe of all indices is refused and
each test meets the indices of the one before.

The aggregations module's own YAML suites
(`modules/aggregations/src/yamlRestTest`, 641 tests, triple-licensed like
the core) are a supplementary corpus, run the same way with `--tests`:
46 (7.2%) on 8642c28 (sub-aggregations), 54 (8.4%) on 4e221ca
(`histogram` and `date_histogram`). Their first failures are now the
aggregation types not served yet (`composite` 40, `percentiles` 26,
`bucket_sort` 23, `moving_fn` 23, `max_bucket` 17, `nested` 17,
`top_hits` 16, ...), the profile API (22), and the `date_range` field
type, which the setup of `date_histogram.yml` maps (15).


## 4. L2 — differential harness

- Topology: dockerized ES 9.6.0 (single node and 3-node) + our node(s), same
  seeds/mappings/datasets, driven by one generator.
- Request sources: (a) ES YAML suites replayed as traffic, (b) property-based
  generation from elasticsearch-specification types (biased to edge cases:
  empty/huge/unicode/numeric limits), (c) recorded Kibana traffic.
- Normalization before diff: canonical JSON; volatile fields (took, _id when
  auto-generated, uuids, timestamps, node names) matched by shape; float
  policy per COMPATIBILITY §2.3; `error.reason` compared by template.
- Every mismatch is a bug or a DIVERGENCES row — triage mandatory, no third
  state.
- Current tools (single node): `tools/diff_http.py` replays the case files
  under `test-oracles/http-cases/` and compares status, Location and body
  bytes. `tools/diff_disk.py` runs a write scenario against both nodes and
  compares the shard's index directory after every step (file names), at
  the end (lucene-dump), and byte by byte (codec ids and checksums masked;
  `.si` diagnostics and gen'd `.fnm` attribute order reported as expected,
  see its docstring).

## 5. L3 — storage corpora

- **Corpus generator** (small Java tool, lives in `test-oracles/`, AGPL):
  writes indices via real ES 9.6.0 covering every field type × doc-values ×
  index options × synthetic source × index sorting × soft deletes × all
  `index.codec` values (default/best_compression/…); plus merged, multi-
  generation, and partially-deleted segment states.
- Assertions: Rust opens & searches each corpus (results diffed vs. Java);
  Rust re-writes → Java opens, searches, **force-merges** (merge is the
  strictest reader); checksums/CRCs verified both ways; `_state` and translog
  round-trips for in-place node takeover (COMPATIBILITY §2.4).
- N-1/N-2: corpora also generated by ES 8.last on the archive path.

## 6. L4 — wire corpora

- **Capture rig**: instrumented Java 9.6.0 pair logs raw frames + decoded
  (action name, TransportVersion, request/response class) during full YAML
  suite runs → golden corpus per TransportVersion.
- Rust tests: decode every golden frame; re-encode; byte-compare where the
  version makes encoding deterministic, else decode-reencode-decode fixpoint.
- Live matrix: Rust↔Java handshakes across all supported TransportVersions,
  compression on/off, TLS on/off.

## 7. L5 — cluster scenarios

Orchestrated (docker compose / testcontainers) scripted scenarios, each with
continuous indexing+search load and an acknowledged-writes ledger:

1. Rust node joins Java cluster (data + master-eligible roles).
2. Rolling replacement J,J,J → R,R,R, one node at a time, health green between
   steps — the MASTER_SPEC §7 acceptance test, automated.
3. Reverse migration R,R,R → J,J,J at every intermediate state.
4. Master failover in mixed cluster (kill Java master → Rust elected; reverse).
5. Chaos: partitions, slow disks, OOM-kill mid-merge, snapshot during
   relocation. Invariant: the ledger shows zero acknowledged-write loss
   (MASTER_SPEC §6, non-negotiable).
6. Upgrade path dress rehearsal per release.

## 7a. L6 — ecosystem

The official clients' own suites are not run yet. A first smoke test,
`test-oracles/python_client_smoke.py`, drives the official Python client
(elasticsearch-py 9.x, installed in a scratch virtual environment, never
vendored) through the calls an application makes first: info and ping, index
creation, index and get, the bulk and scan helpers, a search with terms, avg
and date_histogram aggregations, count, a point in time paged with
search_after, update (partial and scripted) and delete, update_by_query and
delete_by_query, aliases, mappings and settings, reindex, msearch and mget,
cluster health, cat indices, nodes info and stats, cluster state, an index
template with an ingest pipeline, and the client's NotFoundError and
BadRequestError classes. Each call's result is checked. On 2026-12-28, with
client 9.6.2 against a node built from d4721a8: 18 of 18 passed.

## 8. Coverage accounting & dashboard

- The runner maps every test to matrix components (by API/path ownership) and
  writes `verified: {level, suite_pass_rate, last_run}` into
  FEATURE_MATRIX.yaml via `tools/` (humans and implementing agents cannot).
- The compatibility dashboard (MASTER_SPEC plan) renders from the matrix:
  per-component state `unspecified / spec'd / implemented / verified` +
  DIVERGENCES links. No hand-edited status anywhere.

## 9. CI gates (ordered; all blocking)

1. **License/provenance gate**: header scan of changed files (provenance
   header present; origin license ∈ allowed set for the crate; no ELv2
   provenance anywhere) — extends `tools/gen_feature_matrix.py` logic.
2. L0 + clippy/fmt + deny.toml (cargo-deny) dependency audit.
3. L1/L2 slices for touched components.
4. No-silent-drop lint: REST param structs must be exhaustive against the
   endpoint's JSON spec (generated check).
5. Nightly: full L1–L4; weekly: L5–L7; release: everything + §7 test ×3 runs.

## 10. Fuzzing

- API fuzzer: structure-aware (from elasticsearch-specification types),
  differential — a crash OR a divergence is a finding.
- Codec fuzzer: mutated segment files must fail safely in both readers;
  "Java rejects / Rust accepts" (or reverse) is a finding.
- Transport fuzzer: mutated frames against the decoder; memory-safety plus
  protocol-desync findings.

## 11. Agent loop integration

A red conformance slice is itself the work order: implementing agents receive
the failing suite + matrix entry + allowed sources (ARCHITECTURE §6) and are
done when the slice is green and the runner flips `verified`. Performance
regressions (L7) open work orders the same way against the owning component.
