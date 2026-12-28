# ARCHITECTURE — subsystem design

Status: draft v0.1 (2026-12-15). Companion to MASTER_SPEC.md; component-level
source strategies live in FEATURE_MATRIX.yaml. Nothing here is implemented yet;
this is the blueprint the port follows.

## 1. Layer diagram

```
┌─────────────────────────────────────────────────────────────────┐
│  Client surface                                                 │
│  ┌──────────────────────────┐  ┌─────────────────────────────┐  │
│  │ REST API                 │  │ Transport API               │  │
│  │ HTTP/1.1+2 · JSON/NDJSON │  │ ES binary protocol (9.x     │  │
│  │ CBOR/SMILE/YAML bodies   │  │ wire versions, handshake,   │  │
│  │ 8.x compat headers       │  │ serialization = StreamIO)   │  │
│  └────────────┬─────────────┘  └──────────────┬──────────────┘  │
├───────────────┴───────────────────────────────┴─────────────────┤
│  Compatibility core (direct-port-agpl from server/)             │
│  mappings · Query DSL AST · search phases · aggregations ·      │
│  ingest pipelines · cluster state · index/shard lifecycle ·     │
│  snapshots · settings · task management · Painless VM           │
├─────────────────────────────────────────────────────────────────┤
│  Unified search engine                                          │
│  Tantivy-derived core + Lucene-compatibility extensions         │
│  ┌──────────────────────────┐  ┌─────────────────────────────┐  │
│  │ Lucene codec (M0)        │  │ Native codec (M6)           │  │
│  │ bit-compatible 10.x      │  │ optimized, Rust-only        │  │
│  │ segments, N-2 backward   │  │ clusters                    │  │
│  └──────────────────────────┘  └─────────────────────────────┘  │
├─────────────────────────────────────────────────────────────────┤
│  Platform subsystems (port-from-opensearch / clean-room)        │
│  security · ILM/SLM · CCR · async-search · SQL · inference ·    │
│  ES|QL (M5, consider DataFusion) · spatial · monitoring         │
├─────────────────────────────────────────────────────────────────┤
│  Runtime: tokio · object-store-abstracted repositories ·        │
│  mmap/direct-IO storage · OpenTelemetry/Prometheus native       │
└─────────────────────────────────────────────────────────────────┘
```

## 2. Crate layout (workspace)

| Crate | Mirrors (provenance) | Contents |
|---|---|---|
| `core-codec-lucene` | lucene (Apache) + bearing as prior art | Lucene 10.x segment read/write, backward codecs (xpack old-lucene-versions is Apache — direct port) |
| `core-analysis-lucene` | lucene (Apache) | Lucene tokenizers and token filters (StandardTokenizer UAX#29 DFA, LowerCase, Stop, …), token-for-token identical; ES analyzer configuration lives in `es-data` |
| `core-engine` | tantivy (MIT) fork/extension | postings, DocValues, stored fields, merges, vector index (HNSW + quantization) |
| `es-data` | server/ (AGPL) | mappings, field types, document parsing (JSON → Lucene fields), date parsing, analysis chain, synthetic source; `es-index-build` CLI |
| `es-index` | server/ (AGPL) | shard engine (InternalEngine, translog, version map), IndexShard, IndexService/IndicesService, index creation and settings, node environment and node/index state files |
| `es-query` | server/ (AGPL) | Query DSL parse → AST → engine queries; rewrite/caching semantics |
| `es-aggs` | server/ (AGPL) + clean-room analytics | agg framework, buckets/metrics/pipeline |
| `es-ingest` | modules/ (AGPL) | pipelines, processors, geoip |
| `painless` | modules/lang-painless (AGPL) | lexer/compiler/VM; whitelist-compatible stdlib |
| `es-cluster` | server/ (AGPL) | coordination (ES's own algorithm — NOT generic Raft: joins, publication, voting configs, master election), cluster state diffs |
| `es-transport` | server/ (AGPL) | binary protocol framing, StreamInput/StreamOutput serialization registry, version negotiation |
| `es-rest` | server/ + rest-api-spec (AGPL) | endpoint registry generated from elasticsearch-specification (Apache) |
| `es-snapshots` | server/ (AGPL) | repository formats (fs/S3/azure/gcs), restore of original ES snapshots |
| `plat-security` | opensearch-security (Apache) | realms, RBAC, API keys, DLS/FLS; ES-shaped REST surface on top |
| `plat-ilm`, `plat-ccr`, `plat-async`, `plat-sql`, `plat-inference`, `plat-spatial` | respective OpenSearch repos (Apache) | see FEATURE_MATRIX |
| `esql` | clean-room | parser/planner/executor; evaluate DataFusion as execution backend |
| `cr-break-iterator` | clean-room (specs/jdk-break-iterator, black-box JDK probes) | the JDK's Locale.ROOT sentence and word BreakIterator instances (boundaries, random access and their quirks) that the unified highlighter cuts passages with |
| `cr-java-math` | clean-room (specs/jdk-math, the public Java SE Javadoc and black-box JDK probes with randomized golden files) | the java.math numbers as Painless reaches them: BigInteger arithmetic and two's-complement bit operations, BigDecimal arithmetic with its scale and rounding rules under MathContext and RoundingMode, string forms, conversions, hash codes and exception messages |
| `cr-java-net` | clean-room (specs/jdk-net, the public Java SE Javadoc, RFCs 3454, 3490, 3491 and 3492, and black-box probes of the bundled JDK) | the java.net values a Java server shows when it binds: InetAddress hash codes, equality, address-class predicates and text forms, the getAllByName literal grammar and resolver use, the machine's network interfaces as NetworkInterface names and orders them, and IDN.toUnicode as the public suffix matcher of the registered_domain processor reads domains |
| `cr-java-regex` | clean-room (specs/jdk-regex, black-box JDK probes and measured Unicode tables) | java.util.regex as Painless reaches it: the pattern syntax and its errors, Pattern and Matcher semantics on UTF-16 text, the JDK's Unicode properties and case folding, and the read count the regex limit charges |
| `cr-java-util` | clean-room (specs/jdk-util, the public Java SE Javadoc and black-box probes of the bundled JDK) | the java.util formats a Java server reads from its files: the Properties format of plugin descriptors |
| `cr-roaring` | clean-room (specs/roaring, the public RoaringFormatSpec and black-box probes of the bitmap module) | the Roaring bitmap formats the bitmap module reads and writes in place of its RoaringBitmap library: the 32-bit and 64-bit portable layouts, the reader's acceptance and exact errors, the 32-bit validation, base64 decoding, and the canonical run-optimized bytes with the multi-shard OR fold |
| `server-bin` | — | node binary, config, bootstrap, CLI parity |

Rule: one crate never mixes provenance categories; the license gate runs per
crate. Clean-room crates build in isolation and cannot depend on research
artifacts other than published specs.

## 3. Critical design decisions

### 3.1 Lucene format is the contract, Tantivy is an implementation detail

Tantivy's native format is NOT Lucene's. Compatibility Mode therefore needs a
codec layer that reads and writes genuine Lucene 10.x segments (postings,
DocValues, stored fields, norms, points/BKD, KNN vectors, live docs, segment
infos, compound files). Where Tantivy's abstractions can't express Lucene
semantics (e.g., per-segment self-describing codecs, index sorting nuances,
soft-deletes), we extend or bypass Tantivy rather than bend the format.
Prior art: `bearing` crate (alpha, codec modules lucene90–103) proves
feasibility; Rucene shows the porting pitfalls.

**Pinned target (resolved 2026-12-15 from sources):** ES 9.6.0 bundles
**Lucene 10.5.2**. Crucially, ES does not write with the vanilla Lucene codec:
`index.codec=default` resolves to ES's own codec, SPI name **"Elasticsearch96"**
(`server/.../index/codec/Elasticsearch96Codec.java`, AGPL-portable), which
wraps `Lucene104Codec` but substitutes Elasticsearch-custom per-field formats
(ElasticsearchStoredFieldsFormat with Zstd modes, ES postings/doc-values/vector
formats selected by `PerFieldMapperCodec`, synthetic `_id` support). Therefore
`core-codec-lucene` must implement BOTH the vanilla Lucene 10.x format family
AND the ES-custom codec family under their exact SPI names — a segment written
by a Java node names its codec, and a Rust node must resolve it, and vice
versa. All ES-custom formats live in `server/` (triple-licensed → direct port).

### 3.2 Cluster coordination: port, don't substitute

ES's coordination (Zen2-descendant: term/voting configurations, two-phase
cluster-state publication, lag detection, join validation) is wire-visible to
Java nodes. Mixed clusters and rolling upgrades (MASTER_SPEC §7) are only
possible by porting `server/src/.../cluster/coordination` faithfully,
including its quirks. Generic Raft libraries (openraft etc.) are banned for
Compatibility Mode.

### 3.3 Transport serialization registry

Every TransportRequest/Response in ES serializes via hand-written
StreamInput/StreamOutput code keyed by TransportVersion. The port generates a
Rust mirror of this registry from the AGPL sources, with golden-bytes tests
captured from a live Java node (per-version corpora). This is the single
largest mechanical-port surface and the most automatable.

### 3.4 Threading and memory model

- tokio for network and coordination; dedicated rayon-style pools for search
  and merge (mirrors ES's threadpool taxonomy, which is API-visible via
  `_nodes/stats` — names and shapes preserved, values honest).
- No GC: circuit-breaker APIs report real allocator stats (jemalloc/mimalloc
  epochs) mapped into ES's breaker response shapes.
- mmap by default like Lucene's MMapDirectory; hybrid direct-IO for merges.

### 3.5 Scripting

Painless ports directly (modules/lang-painless is AGPL-portable): ANTLR
grammar → Rust lexer/parser, compile to a register VM first (JIT later if
benchmarks demand). The whitelist (painless-spec JSON files) is data —
ported verbatim so script compatibility is testable mechanically.

### 3.6 ES|QL isolation (M5)

Clean-room: grammar and semantics from public docs + elasticsearch-specification
+ black-box differential tests against live ES. The execution engine decision
(own vectorized executor vs. DataFusion) is deferred until M1 provides real
data structures to benchmark against. No code or structure from x-pack/esql.

**MILESTONE (2026-12-16): first queries answered — BM25 bit-equal to
Lucene.** reader.rs (reusable single-segment index handle over the ported
readers: per-field terms maps, postings, norms, stats, bloom-delegate suffix
resolution) + search.rs (TermQuery, BooleanQuery must/should/must_not, BM25
k1=1.2 b=0.75 with Lucene's exact float operation order and the SmallFloat
byte4ToInt norm table, top-k by score desc / doc asc). lucene-search CLI
prints raw f32 score bits for bit-exact differential against a Java
IndexSearcher oracle (test-oracles/SearchTest.java). Result: 16/16 queries
bit-identical in docs, ranks AND score bits — on the 20k-doc Rust-written
index (text norms, freqs, keywords) and on a real ES-9.6.0-written shard.
**Multi-segment + deletions (2026-12-16):** IndexReader opens every segment
of a commit, applies hard deletes (.liv bitsets) and Elasticsearch soft
deletes (docs with a value in `__soft_deletes`, read through generation-
updated .fnm/.dvm files) and — mirroring SoftDeletesDirectoryReaderWrapper —
drops segments whose live count is zero, removing them from docID numbering
AND corpus statistics (score-observable). BM25 stats are summed over kept
leaves with deleted docs still counted, as Lucene does. Boolean scoring
mirrors Lucene's accumulation exactly: conjunction and disjunction sums in
f64 cast to f32, MUST+SHOULD combined by an f32 add (ReqOptSumScorer),
FILTER unscored, long/int point ranges constant-score 1.0; mismatched point
widths fail loudly. Differential (scores bit-exact + counts): 13/13 on a
mixed Rust+Java index (Java hard-deleted, soft-updated into our segment and
flushed a compound segment), 6/6 on a real ES shard with a fully
soft-deleted segment, 11/11 on a 4-segment real ES index with ~730
updates/deletes — where counts also equal Elasticsearch's own _count.
**Exact phrase queries (2026-12-16):** PhraseQuery over our positions with
ExactPhraseMatcher semantics (freq = number of start positions where term j
sits at p+j, overlapping matches counted) and BM25 statistics as
PhraseWeight builds them (per-term float IDFs of every term instance with
docFreq > 0 — duplicates included — summed in f64, cast once; one-term
phrases rewrite to TermQuery). 18/18 phrase queries bit-exact (scores and
counts) across the mixed Rust+Java index, the 4-segment real ES index and
the real ES shard with a dropped segment — including repeated-term phrases
and 5-term phrases. Remaining simplification: eager per-field term maps
(trie seek comes with the query planner).

**MILESTONE (2026-12-16): first REST endpoints, byte-identical to
Elasticsearch over HTTP.** New crate `crates/es-rest` (AGPL, derived from ES
server/ query builders and REST actions; http.rs/json.rs original) and the
`cz-node` binary: `_search` and `_count` (GET/POST, body and URI `q=`), Query
DSL subset translated exactly as ES builds Lucene queries — match / match_phrase
/ term / terms (TermInSet, constant score) / range (point ranges) / bool (empty
-> MatchAllDocs, purely negative -> + MatchAllDocs FILTER) / match_all /
match_none — with ES response key order, raw `_source` copy, Uid `_id`
decoding, track_total_hits=10000 semantics, Java Float.toString score
formatting, and ES's exact error bodies (index_not_found_exception, no
handler found). Unknown parameters and unsupported DSL are explicit 400s.
**Finding:** ES's default "BM25" is LegacyBM25Similarity, which scores with
boost * (1 + k1) = 2.2 × Lucene's BM25 — invisible to the Lucene-level oracle,
caught at once by the HTTP differential; the core crate now takes a query
boost and es-rest selects ES's similarity. Result: 37/37 responses
byte-identical to a live ES 9.6.0 (tools/diff_http.py +
test-oracles/http-cases/), `took` normalized. First external dependency
(serde_json) admitted through the now-active cargo-deny gate (deny.toml:
licenses, bans, sources all ok). Spike limits: field types inferred from
Lucene field infos (mapping metadata pending), ASCII-only standard analysis,
single shard, read-only.

**Cluster-state reading (2026-12-16):** `cz-node --data <path.data>` now
discovers indices like a real node: es-codec reads ES's persisted cluster
state (data/_state — itself a Lucene index read by our own reader, hard
deletes included), concatenates paged `data` blobs per key, inflates
DeflateCompressor streams ("DFL\0" + raw deflate, via miniz_oxide) and
decodes SMILE (smile.rs, implemented from the public format spec: shared
key/value tables, zigzag VInts, 7-bit floats, raw binary) to recover index
names, UUIDs, settings and mappings (deduplicated by `mappings_hash`, whose
docs nest a second compressed blob). The Query DSL is driven by the real
mapping (object properties and multi-fields flattened); unsupported mapped
types (date, dense_vector, geo_point, ...) are explicit 400s. Result: 49/50
HTTP responses byte-identical to live ES across 7 real indices; the one
difference is the deliberate refusal of a `date` term query (ES date terms
use round-up parsing — e.g. a day matches the whole day — to be ported as
its own increment).

**Date fields (2026-12-16):** es-rest/date.rs ports the default format
`strict_date_optional_time||epoch_millis` (FastDateTimeParser grammar:
fixed-width fields, '.'/',' fractions, Z / ±HH[:mm[:ss]] offsets, leading
'-' years; a 4-digit input is a year before epoch_millis is tried) with ES's
round-up defaults (MONTH=1, DAY=1, HOUR=23, MINUTE=59, SECOND=59,
NANO=999999999 — so a month term covers only its first day) and
DateFieldType bound rules (lower: roundUp = !includeLower then +1; upper:
roundUp = includeUpper then -1; term = [parse, parseRoundUp]). Named zones
and date math are explicit errors. 16/16 date queries byte-identical on a
2000-event corpus mixing ISO, offset and epoch-millis timestamps; all four
HTTP suites now 66/66 byte-identical.

**Aggregations (2026-12-16):** es-rest/aggs.rs answers top-level `terms`
(keyword ordinals and long/integer/date values; _count desc then _key asc;
a doc counts once per distinct value; numeric keys, date `key_as_string`)
and the metrics min/max/sum/avg/value_count/stats over the query's live
matches, from doc values. Contract details reproduced: CompensatedSum
(Kahan) in collection order; null for min/max/avg of nothing but 0.0 for
sum; `*_as_string` only for date formats and only when a value exists
(sum always); years past 9999 printed with a leading '+' (SignStyle
EXCEEDS_PAD); unmapped fields give the empty result with the raw format;
response keys in request order (serde_json `preserve_order`, adding
indexmap through the license gate); `size`/`from` coerced like
XContentParser.intValue (numeric strings and floats truncate). 26/26
aggregation responses byte-identical; HTTP total 92/92. Open gap: parse
errors lack ES's `[line:col]` token positions (DIVERGENCES D-0001) — needs a
position-tracking JSON reader.

**Standard analysis (2026-12-16):** new crate `core-analysis-lucene` ports
Lucene's StandardTokenizer (the JFlex 1.8.2 UAX#29 DFA, tables decoded from
the generated Java by tools/gen_standard_tokenizer_tables.py) with
LowerCaseFilter (Character.toLowerCase = simple mapping; differs from Rust's
full mapping only at U+0130) and StopFilter position accounting. Contract
finding: the scanner's never-growing char buffer is what cuts words longer
than max_token_length (UTF-16 units, surrogate pairs kept whole), so the
buffer and ReusableStringReader read sizes are emulated exactly rather than
"simplified". Oracle (test-oracles/AnalyzeDump.java +
gen_analysis_corpus.py): 2.6M token lines identical over 5,123 values
including every Unicode scalar in context, at max_token_length 1/7/64/255;
lowercase identical for all code points. es-rest's match/match_phrase now
use it (the ASCII-only stub and its explicit error are gone); 11/11 Unicode
and punctuation queries byte-identical over HTTP.

**Pre-built analyzers (2026-12-17):** `core-analysis-lucene/src/core.rs`
ports KeywordTokenizer, CharTokenizer (WhitespaceTokenizer, LetterTokenizer),
LowerCaseFilter and StopAnalyzer, giving the keyword, whitespace, simple and
stop analyzers of PreBuiltAnalyzers.
- Contract finding: CharTokenizer's token chars come from the JVM's
  `Character.isLetter` (general category L*) and `Character.isWhitespace`
  (Java's own set: no U+00A0/U+2007/U+202F, but U+001C..U+001F). Rust's
  `is_alphabetic`/`is_whitespace` differ from both. The tables are therefore
  generated from the JDK bundled with ES (tools/gen_java_char_tables.py over
  `AnalyzeDump --chartables`), so they follow the Unicode version ES runs on.
- JVM artifact: the 4096-char IO buffer. CharacterUtils.fill never splits a
  surrogate pair, so blocks are unobservable; the port walks code points.
  Kept: a token ends once it holds 255 or more UTF-16 units (a surrogate
  pair can take it to 256), and KeywordTokenizer emits one token for an
  empty value.
- Oracle: `AnalyzeDump --analyzer <name>` against `analyze-dump --analyzer
  <name>` gives identical token streams for all four analyzers over the
  analysis corpus.
- Text fields index with their analyzer. match uses the search analyzer,
  match_phrase the search quote analyzer, with phrase terms at their
  analyzed positions (stop words leave gaps). `search-analyzers.json`
  220/220; `tools/diff_disk.py analyzers` matches file by file.

**Close and open (2026-12-17):** `IndicesService::close_indices` and
`::open_indices` (es-index) port MetadataIndexStateService.
- A closed index stays an `IndexService` with empty shard cells and one
  `ClosedShard` per shard (shard.rs), which stands for IndexShard on a
  NoOpEngine. It holds the write lock, persists the routing, opens the
  translog once for its stats (which rolls a generation, as every Translog
  construction does), and keeps renewing leases and trimming the translog.
  No Engine type is needed: nothing reads or writes a closed copy.
- JVM artifact: the closing block's role. ES publishes a temporary write
  block, then verifies and flushes each shard under it. Here each shard
  stays locked from its forced flush until it is taken out of its cell, so
  no write lands in between. The blocks publication is still made, because
  the persisted cluster-state version counts it.
- Contract: the publication sequence (blocks, the new state, copies
  reassigned with primary term + 1, shard 0 started, the other shards
  started) and the two index-state writes per operation. These give ES's
  cluster-state and metadata versions and file generations;
  `tools/diff_disk.py close`/`close2` compare the translog and `_state`
  listings after every step.

**MILESTONE W1 (2026-12-16): the Rust write path produces a segment
byte-identical to the one Elasticsearch writes.** Same mapping, same bulk
body (2,000 documents from test-oracles/gen_write_corpus.py: strict mapping
with text/keyword/number/date/boolean fields, multi-fields, nulls,
null_value, ignore_above, coercion, ignore_malformed, arrays, dotted keys,
Unicode), same segment id: the `_0.cfs` and `_0.cfe` written by the Rust
side equal the ones ES 9.6.0 flushed, byte for byte (1,189,876 bytes,
26 packed files). The pipeline: new crate `es-data` parses mappings and
documents the way ES's DocumentParser does (metadata fields, field order,
multi-fields, `_field_names`, `_ignored`, coercion and error messages), then
core-codec-lucene's `indexing_chain` (IndexingChain port: field numbering,
the per-field hash that fixes doc-values and points flush order, norms) and
es-codec's `es_writer` (Elasticsearch96 routing) write the segment.
Writer-side choices that Lucene makes and readers do not see had to be
ported as contracts, not approximated: Lucene104 doc blocks
(dense / FOR / bitset by cost), competitive impact sets per block
(CompetitiveImpactAccumulator), the singleton doc delta in term metadata,
LZ4 exactly as Lucene implements it (its hash tables keep state across calls
on purpose, and the output depends on it) for stored fields, doc-values
term dictionaries and block-tree suffixes (plus lowercase-ASCII suffix
compression), BKD leaf encodings (DocIdsWriter's six doc-id layouts, cost-
based value encodings), a trie node header quirk (`(0 - 1) << 5` sets the
top bits), and the compound file's size-ordered packing, whose ties follow
a binary heap fed in java.util.HashSet order (modelled in java_hash.rs,
including JDK 19+ `HashSet(Collection)` sizing, checked on the bundled
JDK 27). Validation: TermsDump and field-info dumps identical; CheckIndex
-level 3 clean at 2,000 and 90,000 documents; at 90,000 documents (one bulk,
one ES segment) the `.cfs` is again byte-identical: 48,875,145 bytes,
exercising level-1 skip data, BPV_21 point doc ids, multi-block doc values
and ~600 stored-field chunks. (Throughput note: ES indexed that bulk in 5.5 s,
es-index-build takes ~10 s single-threaded including JSON parsing.) Not byte-equal by design:
the `.si` diagnostics (JVM/host values and a timestamp, written by Lucene in
a per-run random order — DIVERGENCES D-0002) and the commit point
(segments_N user data belongs to the engine slice). Next: REST write APIs
(create index / index / bulk / refresh / get) persisting ES's on-disk layout.

**MILESTONE W2 (2026-12-16): a single-node write path that Elasticsearch
cannot tell apart, over HTTP or on disk.** New crate `es-index` (AGPL, ported
from server/) puts IndexShard, IndexService/IndicesService,
MetadataCreateIndexService, NodeEnvironment, GatewayMetaState and
RefreshListeners on top of the engine/translog slice:
- Index metadata persists as state files the way ES writes them: v3 when
  the index is created, v4 with the in-sync allocation id once the primary
  starts, then term and version bumped at every restart.
- The node keeps a stable id in NodeMetadata (`node-N.st`) and holds
  `node.lock`.
- The periodic shard tasks run on a scheduler thread: refresh every
  `refresh_interval`, translog trim, inactivity flush.
- `refresh=wait_for` uses refresh listeners and forces a refresh at
  `index.max_refresh_listeners`.

es-rest gains the REST layer proper. rest.rs ports BaseRestHandler's
parameter contract: unrecognized parameters get Lucene-Levenshtein "did you
mean" suggestions, but only from the names the handler actually read, so
names read behind `hasParam` are never suggested. It also ports the
body-not-consumed check, RestUtils decoding, and error rendering with ES's
metadata order. On top of it come the handlers for create/delete index,
index/`_create`/auto-id documents, bulk (BulkRequestParser line handling,
error messages and BulkRequest.validate aggregation), get/head, refresh and
flush. `_search` and `_count` now read their URL parameters in ES's exact
order (search_params.rs).

Contract findings:
- Create-index body keys are checked in `java.util.HashMap` iteration order,
  so which error is reported first depends on key hashing (reproduced with
  java_hash).
- A bulk body's JSON error is an `IllegalArgumentException` subclass, so it
  passes through unwrapped, while other parse failures become
  `could not parse bulk request body`.
- An action line whose source line never arrives is dropped, not
  reported.

Results:
- **HTTP differential:** 121/121 write-path responses are byte-identical to
  a live ES 9.6.0. That is 48 create-index cases (settings and time-value
  parse errors, mapping errors, invalid names, parameter errors) and 73
  document, bulk, get, refresh and flush cases. Generated ids, uuids and
  `took` are normalized. Search adds 151/151 (48 new parameter-order
  cases), for 272 in total. tools/diff_http.py now sends raw NDJSON, runs
  setup steps and compares the Location header.
- **Disk:** a 5,000-document cz-node shard passes CheckIndex `-level 3`.
  Copied into a live ES data directory, ES lists it under `GET /_dangling`
  and imports it (`accept_data_loss`). ES recovers it from the existing
  store, replays the one unflushed translog operation, and serves the same
  `_count`, the same scores and the same realtime GET as cz-node.

Still different:
- DIVERGENCES rows D-0001 (Jackson message text), D-0004, D-0005 (deflate
  bytes of the mapping inside the state file), D-0006 and D-0007.
- D-0003, the `X-elastic-product` header, is escalated to the maintainer
  (decided 2026-12-24: sent, as a wire-contract value).
- Explicit `feature_not_supported` gaps are listed in the FEATURE_MATRIX
  `server` notes.

Next: overwriting and deleting documents (soft-delete doc-values updates),
and writing the global cluster state (PersistedClusterStateService), so that
ES adopts cz-node data without a dangling import.

**MILESTONE W3 (2026-12-16): overwrite and delete, identical on disk to what
Elasticsearch writes.**

What was added:
- core-codec-lucene ports the parts of IndexWriter that soft deletes need
  (`index_writer.rs`, `dv_updates.rs`, `field_numbers.rs`):
  - segment naming and the SegmentInfos version count;
  - `softUpdateDocument`;
  - buffered doc-values updates, written at refresh and at commit as gen'd
    `_N_G.fnm` and `_N_G_Lucene90_0.dvd/.dvm/.dvs` files;
  - dropping fully deleted segments unless SoftDeletesRetentionMergePolicy
    still retains one of their operations;
  - IndexFileDeleter.
- The es-index engine ports these InternalEngine paths:
  - planIndexingAsPrimary and planDeletionAsPrimary;
  - delete tombstones;
  - no-op tombstones for documents that fail inside Lucene;
  - LiveVersionMap tombstones with `gc_deletes` pruning;
  - translog replay of deletes and no-ops.
- es-rest serves `DELETE /{index}/_doc/{id}` and bulk `delete` items. A
  not_found item is answered with 404 and is not a bulk error. Deletes never
  auto-create an index.

Contract findings:
- **SegmentInfos.version** also moves when a buffer takes a new segment
  name (its first document), not only when a segment is published. Before
  this was ported, commits carried a lower version than ES's.
- **Bloom filter size.** ES87BloomFilter sizes its filter as maxDoc × 10
  bits rounded up to whole bytes, with no minimum, so a one-document segment
  gets 2 bytes. The W1 port had a 64-bit floor that 2,000- and 90,000-document
  segments never reached.
- **Attribute order in gen'd `.fnm`.** ES's field-infos wrapper interns
  attribute maps with `Map.copyOf`, whose order follows a per-JVM random
  salt, so this order changes with each node start: 8 runs of the bundled
  JDK 27 gave 3 orders. cz writes plain Lucene's order, which is one of
  them. tools/diff_disk.py compares these files field by field, as maps.
- **When internal refreshes happen.** Each internal refresh writes a
  segment, so its timing is part of the disk contract. Two version-map rules
  decide it:
  - An append with a fresh auto-generated id outside safe-access mode is
    not recorded and marks the map unsafe. The next explicit-id write,
    delete or realtime GET refreshes first. Safe access is inherited across
    refreshes only while the map keeps needing it.
  - The first realtime GET that finds its id in the map without a translog
    location switches on location tracking (REST gets always ask to read
    from the translog). After that, realtime GETs of unrefreshed documents
    are answered from the translog operation, without a refresh.

Results:
- **HTTP differential:** `write-deletes.json` is 65/65 byte-identical. It
  covers overwrite, realtime and non-realtime get, delete and not_found,
  `if_seq_no` conflicts, create after delete, searches over deleted
  documents, bulk deletes and their validation errors. With the earlier
  files that makes 337 cases.
- **Disk differential:** new tool `tools/diff_disk.py`, with four
  scenarios:
  - `probe`: refresh, overwrite, delete and flush in separate segments;
  - `buffer`: updates inside one buffer, a tombstone-only segment, a field
    first seen in a later segment;
  - `gets`: translog-served realtime gets;
  - `autoid`: unsafe-map refreshes.

  In all four, the file names in the index directory match ES after every
  step, and the final lucene-dump is identical. Every byte matches too,
  apart from D-0002 (`.si` diagnostics) and the gen'd `.fnm` attribute
  order. In `autoid`, the auto-generated ids differ by nature.
- **CheckIndex** finds no problems in cz shards with soft deletes and gen'd
  updates.
- **Dangling import:** ES imports a cz shard that holds overwrites, deletes
  and a deleted buffered document. It serves the same GETs (versions,
  seq_nos, 404s) and the same `_count`, and its own next writes continue
  the history: seq_no 8 under primary term 2.

New divergences: D-0008 (a document that fails inside Lucene takes no doc
slot) and D-0009 (no streamed stored-field files while documents are
buffered).

**MILESTONE W4 (2026-12-16): the persisted cluster state. ES and cz-node
adopt each other's data paths, with no dangling import.**

What was added:
- core-codec-lucene:
  - IndexWriter `OpenMode.CREATE` and `deleteAll`; soft deletes are now
    optional (the `_state` index has none);
  - `lucene104_codec.rs`, the plain Lucene104 codec configured the way
    PersistedClusterStateService configures it (compound files,
    BEST_SPEED stored fields).
- es-codec:
  - `cluster_state.rs` loads the `_state` index with
    PaginatedDocumentReader's checks and writes full states; the commit
    user data is written in Java HashMap order;
  - a lossless SMILE tree (`SmileValue`), so ES's global metadata document
    is written back token for token, with the customs cz does not model
    (templates, ILM policies, ingest pipelines, data streams, persistent
    tasks, licenses);
  - the gateway form of IndexMetadata: `mappings_hash` plus separate
    mapping documents keyed by CompressedXContent's SHA-256.
- es-index `gateway.rs` ports GatewayMetaState for a single master-eligible
  node:
  - load the state, or bootstrap a cluster with this node as its only
    voter;
  - check the node id, the node version, the voting configuration and the
    projects, failing explicitly on what is not supported;
  - win an election at each start, then publish twice per index creation
    and once per deletion. A deletion adds an index-graveyard tombstone,
    purged at `cluster.indices.tombstones.size`;
  - write the empty manifest and remove legacy global files
    (MetaStateService.unreferenceAll).
- IndicesService takes its indices from the state:
  - an index cz can serve (open, one shard, metadata and mapping it
    models) is reopened as a restarted primary, with primary term + 1;
  - any other index is served read-only, and its documents are written
    back byte for byte;
  - index folders the state does not list are dangling: they are logged
    and not imported.

Contract findings:
- **Gateway IndexMetadata** is the state-file form with the mapping
  replaced by its hash. Of the ES test node's 32 index documents, 31 parse
  and re-encode byte for byte (`es-state-dump <state> --roundtrip`). The
  32nd carries ILM metadata, so it is refused and kept read-only.
  Unknown keys are always refused, so adopting an index never drops
  metadata.
- **Varying-bits-per-value numeric doc values** (a reader bug, found by
  adopting `w2`). Java reads the blocks through a slice that starts at
  `valuesOffset`. cz reads the whole `.dvd` file, but started its block
  walk at offset 0, so every numeric field stored in multi-block encoding
  read garbage. `w2`'s `_seq_no` over 90,000 documents is one such field.
  Fixed, with a regression test. Value arithmetic now wraps, like Java's
  `long`.

Results:
- **ES → cz:** cz-node on a copy of the ES test node's data path adopts 29
  of its 32 indices as writable, including `w2` with 90,000 documents. It
  serves 3 read-only, each for a stated reason: a `geo_point` mapping,
  `_data_stream_timestamp`, and ILM metadata.
- **cz → ES → cz:** a second ES 9.6.0 started on the data path cz wrote
  comes up green with all 40 primaries (the 32, plus 8 that cz created
  during the disk differential) and no dangling indices. cz then
  reopens the state ES wrote incrementally (many segments, hard deletes).
  cz then creates, writes to and deletes indices, and ES sees all of it:
  the new index and its documents, the deletion and its tombstone. The
  term went 17 (ES), 18 (cz), 19 (ES), 20 (cz).
- **Fresh cz cluster → ES:** ES keeps cz's cluster UUID, moves to term 2,
  recovers a document cz never flushed from cz's translog, and lists no
  dangling indices.
- **Differentials:** the HTTP differential is unchanged at 337/337
  byte-identical, plus the D-0001 cases. All four disk scenarios match.

New divergence: D-0010 (every publication rewrites the whole state; ES
writes incrementally).

Next: `GET /`, `_cluster/health`, get index and get mapping; then dynamic
mapping; then running ES's YAML REST test suite as the progress measure.

**MILESTONE (2026-12-17): node identity, cluster health, and `?pretty` /
`?human`, all byte-identical to ES.**

What was added (es-rest):
- `GET` and `HEAD /`, ported from the rest-root module.
  - `name` and `cluster_name` come from `-E node.name=` and
    `-E cluster.name=`. Their defaults are ES's: the host name and
    `elasticsearch`.
  - The version block states the 9.6.0 contract: the version number,
    Lucene 10.5.2, wire 8.19.0 and index 8.0.0.
  - `build_hash`, `build_date` and `build_type` describe cz's own build.
    `build.rs` takes the first two from git. The differential masks these
    three fields.
  - Like ES, `GET /` pretty-prints when no `pretty` parameter is given.
- `?pretty` follows Jackson's DefaultPrettyPrinter layout on every
  response, errors included:
  - two-space indents and `" : "` after field names;
  - `{ }` and `[ ]` for empty containers;
  - a trailing newline.
- `?human` is accepted everywhere. Only responses that have human-readable
  fields change.
- `GET /_cluster/health[/{index}]` ports TransportClusterHealthAction for
  one node:
  - every `wait_for_*` condition, including the `>=N`, `ge(N)` and similar
    forms of `wait_for_nodes`;
  - `level=cluster|indices|shards`, `local`, `timeout` and
    `master_timeout`;
  - the 408 answer on timeout, and the strict check that a missing index
    name causes;
  - `active_shards_percent`, rounded HALF_UP in its human form.
  - The `indices` map follows the iteration order of a Java HashMap.

Contract findings:
- `wait_for_active_shards` rejects every negative count, `-1` included,
  with `shard count cannot be a negative value`. Only `all` means all
  shards. The index-settings parser had accepted `-1`; that is fixed.
- ES's health answer orders indices by the iteration order of a Java
  HashMap. Where hash buckets collide, the order depends on insertion order,
  which ES does not fix. cz inserts names in sorted order, which matches
  every case observed.

Results: `rest-root.json` 23/24 and `cluster-health.json` 40/40. The
remaining root case is `GET /_nope?pretty`, which ES answers from the
get-index route. Every earlier differential file is still byte-identical.

**MILESTONE (2026-12-17): index metadata APIs and index expressions,
byte-identical to ES.**

What was added (es-rest):
- `resolver.rs` ports IndexNameExpressionResolver over the node's project
  view: indices served writable and read-only, plus the data streams of an
  adopted cluster state. It handles:
  - wildcards and `-` exclusions, `_all`, and `*,-*`;
  - the `::data` and `::failures` selectors and static `<...>` names;
  - the hidden-index dot rule, and data streams expanding to their
    backing indices;
  - the `must not start with '_'` and remote-expression checks;
  - every IndexNotFoundException form: single name, `[null]` with an
    expression list, and `and no indices exist`.
- `indices_options.rs` ports IndicesOptions.fromRequest (`expand_wildcards`,
  `ignore_unavailable`, `allow_no_indices`, `ignore_throttled`), including
  its error texts.
- `GET/HEAD /{index}`, `_mapping` and `_settings` (with `{name}` patterns).
  `settings_xcontent.rs` renders Settings in both layouts and adds
  `?human`'s `creation_date_string` and `version.created_string`; the
  latter comes from the embedded IndexVersions release table.
- Literal top-level API paths of rest-api-spec that cz does not serve
  answer feature_not_supported naming the API, rather than falling into
  get index.

Contract findings:
- **Nested settings** (the default layout) are built from Java HashMaps
  created for two entries, one per level. Members print in HashMap
  iteration order, which the bucket model reproduces exactly; a level keyed
  `0..n-1` becomes an array.
- **Response map orders:**
  - get index sorts its names.
  - get settings fills a HashMap sized for the indices. Within a bucket,
    the order follows insertion, and for wildcards that order comes from a
    HashSet of records hashed with an enum's identity hash, so it changes
    from one JVM to the next.
  - get mapping fills an HPPC 0.8.1 map. Over `_all` its order changed
    between two identical requests; over explicit names it is stable but
    not modelled (D-0011). The differential compares such cases as member
    sets (`unordered_keys`).
- **`?human` quirk:** get settings tests `hasParam("human")`, so
  `?human=false` still adds the human fields.
- **Invalid `flat_settings` on get index** is read only while the first
  index is encoded. The exception then makes Netty close the connection
  without a response, and cz does the same. With `features=mappings` the
  bad value goes unnoticed.

Results: `get-index.json` 156/156, and `rest-root.json` is now 24/24.
Every other differential file is unchanged.

**MILESTONE (2026-12-17): dynamic mapping, byte-identical to ES.**

What was added:
- es-data `document.rs` ports the dynamic half of DocumentParser,
  DynamicFieldsBuilder and DocumentParserContext. Parsing a document now
  returns its fields plus a `DynamicUpdate`: the mappers built for unmapped
  paths, in creation order.
  - JSON tokens map to long, float, boolean or object. A string becomes
    a date (date_detection, the two dynamic formats in order), a long or
    float (numeric_detection), or else text with a `keyword` multi-field.
  - Within a document the first mapper built for a path wins. Later values
    for the path parse with it and fail with its type.
  - `dynamic` true, false and strict apply per object. `runtime` builds no
    objects and refuses leaf values (runtime fields are not supported).
  - The depth limit (20) is checked before the field budget
    (1000 − fields already mapped), as NewFieldsBudget does.
- es-data `mapping.rs` adds `merge_dynamic`, plus `float`, `double`, date
  `format`/`locale`, and root `date_detection`/`numeric_detection`.
  `date.rs` parses both dynamic formats.
- es-index runs MetadataMappingService's flow as TransportShardBulkAction
  drives it:
  - the engine answers `MappingUpdateRequired` before a seq_no is taken;
  - the write loop releases the shard and merges the update under the
    gateway lock;
  - an unchanged mapping source publishes nothing;
  - otherwise it publishes mapping_version+1, adds
    `index.mapping.retains_unmapped_fields` when the mapping can now retain
    unmapped fields (settings_version+1), rewrites the index state file,
    swaps the mapping into the shard and retries, up to 8 times.
  Lock order stays gateway → shard.

Contract findings (verified on a live node):
- **The mapping is published even when the write then fails.** A `_create`
  conflicting on its id still adds the new fields, because the update runs
  before version resolution.
- **A JSON float maps to `float`**, not `double`, and previews in errors as
  Java's `Float.toString` (`'Infinity'` for 1e39).
- **Error locations follow the token stream:**
  - a field error on an object or array value points at its closing
    bracket, which readValue consumed;
  - a strict refusal of a dotted key's intermediate part points at the key,
    since DotExpandingXContentParser makes up that token at the key;
  - a value inside an array handed to an object mapper reports
    `tried to parse field [null]`.
- **The slash date format** maps with `"locale":""`. Locale.ROOT echoes
  as the empty string.
- **Boolean parameters** on objects and the root fail with
  `Failed to parse mapping: Could not convert [name] to boolean`. That is
  caused by an `illegal_argument_exception` with the same text, itself
  caused by `Failed to parse value [x] as only [true] or [false] are
  allowed.` On fields the outer reason is `Failed to parse mapping:
  Failed to parse value [x] ...`, and the cause sits directly under it.

Results: `dynamic-mapping.json` 90/90, and every other differential file
is unchanged. The Jackson accessor errors (wrong token type for a field)
match except for the inner `caused_by` (D-0001).

## 4. Build-vs-extend decision for Tantivy

Evaluated at M0 with a spike: implement Lucene90 postings read atop (a) forked
Tantivy internals, (b) standalone codec crate feeding a thin engine trait.
Decision criteria: segment-merge fidelity, per-field codec dispatch, API
stability under our fork. FEATURE_MATRIX stays agnostic; crates `core-engine`
and `core-codec-lucene` encode whichever wins.

**Spike result (2026-12-15), metadata layer:** `crates/core-codec-lucene`
(standalone, no Tantivy dependency) reads a real shard written by a live
Elasticsearch 9.6.0 node: `segments_N` commit (format 10, incl. ES user data —
translog uuid, seq_no checkpoints), per-segment `.si`
(Lucene90SegmentInfo), `.fnm` (Lucene94FieldInfos, incl. points/dense_vector/
soft-deletes flags), and `.cfe/.cfs` compound container, with all index-header
ids, generation suffixes and CRC32 footers verified. Live confirmations:
segments are written under codec SPI name `Elasticsearch96` (§3.1); ES uses
soft-deletes (hard=0 on delete; `__soft_deletes` DV field); updated-generation
`_N_<gen>.fnm` files appear alongside compound originals (fieldInfosGen).
**Spike result (2026-12-15), terms + postings:** the same crate now enumerates
the terms dictionary (Lucene103 BlockTree: .tmd metadata, trie root in .tip,
DFS over .tim blocks incl. floor chains and singleton-run stats) and decodes
postings from .doc (group-varint remainder blocks, freq-LSB encoding,
singleton fast path; bit-packed 256-doc full blocks are an explicit
not-yet-implemented error). **Differential test passed**: a Java oracle
(test-oracles/TermsDump.java, running the real ES/Lucene jars from the distro
with a stubbed ES logging SPI) produces line-identical terms/df/ttf/postings
for every indexed field of both segments of the ES-written shard.
Format intel recorded: Lucene104 raised BLOCK_SIZE to 256 (was 128);
ES wraps `_id` in its own ES87BloomFilter postings format (server/, AGPL —
a later increment); the .tip index is a custom trie (replaced the FST in
Lucene 10.3) and is only needed for seeks.

**Spike result (2026-12-15), packed FOR blocks:** full 256-doc block decoding
is implemented and differentially verified on two generated 10,000-doc
ES-written corpora (hash-identical postings vs. the Java oracle). Covered on
real data: all three block encodings (FOR bit-packed deltas — generic decode
written as the exact inverse of Lucene's generic encode, round-trip tested
for bpv 1–32; dense byte-0; unary bitset), PFOR freq blocks (bpv>0 with patch
exceptions and the all-equal fast path), level0 skip entries (vint15/vlong15),
level1 skip entries at 8,192-doc boundaries, and consumption of pos-skip
metadata for positional fields. ForUtil's layout is SIMD-lane collapsed
(8/16/32-bit lanes packed by whole-register shifts) — the generated per-bpv
Java decoders are a JVM/SIMD artifact; the layout itself is the contract.
**Spike result (2026-12-15), positions:** .pos decoding implemented (PFOR
blocks of 256 position deltas spanning doc boundaries, vint tail; the
payload/offset tail variants are explicit errors for now) and verified
hash-identical to the Java oracle on three corpora, including a generated one
with ttf=20,000 (78 full PFOR position blocks, bpv>0, varied per-doc freqs).
**Spike result (2026-12-15), ES87BloomFilter:** first direct AGPL port from
elastic/elasticsearch server/ code. .bfm meta (delegate groups + per-field
filter pointers) and .bfi filters parse; _id terms route through the delegate
(Lucene104 under its own segment suffix) into the existing readers; the
MurmurHash3-128/x64 port (seed 104729, 7 probes from one hash) is validated by
a zero-false-negative check over every enumerated _id term. All four corpora
now diff line-identical against the Java oracle including binary _id terms.
**Spike result (2026-12-15), stored fields:** Lucene90 compressing format
(ES mode LUCENE / BEST_SPEED) reads end-to-end: .fdm (chunkSize; header
versions differ per file: Meta=1, Idx=0, Data=1), .fdt chunk walk (docBase,
token, StoredFieldsInts-packed field counts and lengths), LZ4-with-preset-dict
decompression (the dict is the chunk's own first bytes; each block
decompresses against the dict, not prior blocks), and full document
deserialization (string/binary/ZInt/TLong/ZFloat/ZDouble). All 30k+ documents
of the four corpora (incl. _source JSON and deletion tombstones) are
line-identical to the Java oracle. Not yet exercised on real data: sliced
chunks (docs > 2x chunkSize); not implemented (honest errors):
BEST_COMPRESSION deflate, ES Zstd814 modes.
**Spike result (2026-12-15), doc values:** Lucene90DocValuesFormat reads all
five types (NUMERIC, BINARY, SORTED, SORTED_SET, SORTED_NUMERIC) with the full
machinery: IndexedDISI doc sets (ALL/DENSE/SPARSE blocks), DirectReader
bit-packing, DirectMonotonic addresses, gcd/table/varying-BPV numeric
encodings, and the LZ4 prefix-compressed terms dictionary (64-term blocks).
Also fixed on the way: gen'd field-infos (.fnm with fieldInfosGen suffix) and
gen'd per-field DV update files (header suffix "<gen36>_<format>_<suffix>"),
plus BlockTree suffix compression algorithms 1 (lowercase-ASCII) and 2 (LZ4)
in the terms dictionary. Differential: five corpora line-identical with the
Java oracle across terms/postings, stored docs, and 178k doc-values lines
(incl. a 10k-term dictionary, multi-valued ord sets and sparse DISI).
Remaining codec read increments: ES Zstd814 stored fields, deflate stored
fields, payload/offset position tails, points (BKD), norms, term vectors,
KNN vectors.

**Spike result (2026-12-15), segment WRITING:** segment_writer.rs produces a
complete one-segment vanilla-Lucene104 index (segments_N, .si, .fnm,
BlockTree terms as a single root leaf block with a childless trie root,
.doc group-varint postings with singleton inlining, .psm, LZ4-preset-dict
stored-field chunks as valid literal-only streams, .fdx/.fdm via ported
DirectMonotonicWriter/DirectWriter with read padding). Validation:
**Lucene CheckIndex -level 3 with assertions passes** ("No problems were
detected"); Java reads it line-identically to the Rust reader; and a Java
IndexWriter APPENDs a document and **force-merges the Rust segment into a new
one** — the strictest write-compat test (COMPATIBILITY 2.4). Format intel:
TrieBuilder pads each field's trie with 8 zero bytes for readLong
over-reading; Java's LZ4.decompress is a do-while that consumes one token
byte even for empty input (our reader had diverged — fixed). Writer limits
are explicit panics: <=1023 docs, docFreq<256, DOCS-only fields, no dv.
**Spike result (2026-12-16), real trie + multi-block terms dicts:**
terms_writer.rs ports TrieBuilder (frontier save: children frozen before
parents; leaf / single-child / multi-children encodings with BITS / ARRAY /
REVERSE_ARRAY child strategies chosen by byte cost) and the BlockTree
pending-stack block writer (min 25 / max 48 items, floor splitting, sub-block
entries, StatsWriter singleton runs). Writer-side freedom exercised: suffix
compression is always NO_COMPRESSION (a heuristic choice in Java, not
contract). Validation on a 1000-doc / 12k-term index with clustered and
widely-spaced prefixes: CheckIndex -level 3 + assertions passes (its term
seeks walk the trie), Java reads line-identical to the Rust reader, Java
force-merge succeeds, and CODEC_DEBUG confirms all three child strategies and
floor blocks occurred on disk. The 48-term single-block limit is gone.
**Spike result (2026-12-16), doc values WRITING:** dv_writer.rs ports the
Lucene90 consumer for dense NUMERIC and single-valued SORTED_SET fields:
packed values via DirectWriter (writer freedoms taken, all reader-legal: no
gcd, no table, no value blocks), the 64-term LZ4-block terms dictionary
(literal-only streams), block addresses and the reverse terms index
(1024-term sort keys) via DirectMonotonicWriter. Sparse fields are an
explicit panic until IndexedDISI writing lands. Validation: CheckIndex
-level 3 passes with 6 dv fields (lookupOrd/lookupTerm walk our dictionary
and reverse index); Rust/Java reads are line-identical (6,000 dv lines); a
Java force-merge re-encodes the dv segment and the result passes CheckIndex
again.
**MILESTONE (2026-12-16): a live, unmodified Elasticsearch 9.6.0 serves
search from a Rust-written shard.** New crate `crates/es-codec`
(direct-port-agpl provenance, from elastic/elasticsearch server/) assembles
the Elasticsearch96 codec family: Uid _id encoding (0xFE BCD numeric / 0xFF
UTF-8), ES87BloomFilter writing (.bfm delegate groups + .bfi bits over the
ported Murmur3), service fields (_id bloom-wrapped postings + stored binary,
_source stored, _version/_seq_no/_primary_term dense NUMERIC dv), user
keyword fields (DOCS postings + SORTED_SET dv), and the commit
(codec "Elasticsearch96", shard user data). `es-splice` writes the segment
into a stopped shard and advances the translog.ckp **global checkpoint**
(ported Checkpoint V4) — without that, ES's safe-commit recovery selects the
previous commit and deletes the spliced files (verified empirically).
Result: _count=5, query_string search with BM25 scores and decoded _ids,
realtime GET by _id (bloom path + stored fields + dv metadata), terms
aggregation and sort over our SORTED_SET doc values — all answered by stock
ES over Rust-written data. core-codec-lucene's segment_writer was refactored
into reusable public builders (fnm/postings group/stored/si/segments_N).
Known spike limits (explicit): _seq_no written without BKD points (unused by
these query paths), dense dv only, docFreq < 256.
**Spike results (2026-12-16), write-path limits lifted:** (1) postings_writer
ports Lucene104PostingsWriter — freqs (group-varint LSB trick), positions
(PFOR blocks + tails, lastPosBlockOffset), full 256-doc blocks with level0
skip entries and impacts (one (maxFreq, norm=1) pair while norms are
omitted), PFOR freq blocks; pfor_encode round-trip tested. (2) IndexedDISI
writing (SPARSE u16 / DENSE bitmap+rank / ALL blocks, terminator, jump
table) enables sparse NUMERIC and SORTED_SET doc values. (3) Stored fields
write multiple chunks (1024-doc / 80 KiB triggers, dirty accounting),
lifting the 1023-doc cap. Validation at 6,000 docs: CheckIndex -level 3,
line-identical Rust/Java reads (72k term lines incl. positions, 44k dv
lines incl. DENSE and SPARSE DISI), Java force-merge. (4) Norms (.nvm/.nvd) read AND write with the
SmallFloat intToByte4 length encoding; text fields now keep norms by default
and full-block impacts use real (maxFreq, min unsigned norm) pairs.
(5) Level1 skip entries (every 32 blocks / 8192 docs) with level1 impacts,
lifting the docFreq cap. Validation at 20,000 docs: CheckIndex -level 3,
line-identical reads across 240k term lines / 147k dv lines / 20k norms,
Java force-merge. (6) BKD points, 1D read and write
(points.rs / points_writer.rs): recursive packed index, leaf doc-id
encodings (CONTINUOUS/BITSET/DELTA16/BPV_32/legacy read; BPV_32 written),
all-equal / low-cardinality / high-cardinality leaf values. 40k points over
multi-level trees pass CheckIndex, line-identical diffs and Java merge.
The ES segment now writes _seq_no WITH its points index, re-verified
end-to-end against live ES (search/GET over the re-spliced shard).
Remaining explicit limits: no payloads/offsets, dv skippers, Zstd814/deflate
stored fields, KNN vectors, term vectors (BPV_21/24 doc ids and sliced stored
chunks landed with W1). The standalone-crate approach
holds; the Tantivy fork question moves to the search/merge increment.

## 5. Differential-testing architecture (the development loop)

```
 elasticsearch-specification (Apache) ─┐
 ES REST YAML tests (AGPL)            ─┤→ generated conformance suite
 captured golden bytes (transport)    ─┘        │
                                                ▼
                live ES 9.6.0  ◄── same input ──►  Rust node
                     │                                │
                     └────────── diff engine ─────────┘
                        (normalized JSON / bytes / scores with ulp tolerance)
```

Every component's "done" = its slice of the conformance suite is green and its
FEATURE_MATRIX entry flips `verified: true` (field added by the test runner,
not by humans). The compatibility dashboard renders straight from the matrix.

## 6. Agent workflow constraints (normative)

1. An implementing agent's input = FEATURE_MATRIX entry + allowed source paths
   + the conformance tests for that component. Nothing else.
2. ELv2 paths are mounted read-only in research contexts only; implementation
   contexts physically lack them (separate checkouts).
3. Ported files carry provenance headers (MASTER_SPEC §5); CI rejects files
   without one.
4. Any unsupported parameter or behavior gap discovered mid-port is recorded
   as an explicit error path + matrix note, never silently dropped.
