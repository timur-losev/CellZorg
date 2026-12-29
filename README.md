# CellZorg

CellZorg is a search engine written in Rust that aims to be compatible with
Elasticsearch 9.6.0. Compatibility here covers four layers:

- the same REST API, down to the bytes of its responses;
- the same Lucene 10 index files on disk;
- later, the same node-to-node transport protocol;
- so, in the end, a mixed cluster where nodes can be swapped one at a time.

The core is a direct port of the Elasticsearch server code, which is
triple-licensed; this project takes it under AGPL-3.0. Lucene is ported under
Apache-2.0. Features that exist only under the Elastic License are rebuilt
clean-room or ported from OpenSearch. See [LICENSE](LICENSE),
[THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md) and the rules in
[AGENTS.md](AGENTS.md).

> **Status: early, not for production.** A single node serves a growing part
> of the REST API over Lucene-format indices (milestone M1). There is no
> clustering yet.

## Progress at a glance

*Last updated 2026-12-29, at commit 86bdb2c (YAML run 415), with documents in the columnar and logsdb_columnar index modes, their keyword, ip and text columns queried, sorted, index-sorted, aggregated, collapsed and fetched as doc values, the `_id` mapping's mode, text fields with doc values, per-prefix `dynamic` and `enabled` in `prefix_properties`, the `on_failure: ignore` failure column, keyword multi-fields, the `columnar_stored` source mode, match_only_text doc values and flattened fields in the columnar, logsdb and time_series index modes, geo_point fields and nested objects under synthetic source, sparse_vector fields, `indices_boost`, the `diversify` retriever, `function_score` queries, exact knn searches on scalar-quantized vector fields, Painless score scripts in `script_score` queries and `function_score` functions, the script rescorer, the field API in score scripts, script fields, Painless constant folding and the compiler's control-flow checks, runtime fields in mappings (defined, validated, stored, merged and listed by field capabilities), rollover over aliases (its conditions, dry runs and the alias swap), index shrink, split and clone (the source shards' segments copied into the target's shards with Lucene's `addIndexes`, a split's documents deleted by their routing), index allocation filters (`index.routing.allocation.include`, `exclude` and `require`, matched against this node and reported by allocation explain), the merge scheduler settings, partitioned routing (`index.routing_partition_size`) and `_routing` kept in doc values, with the split of such indices, the explain API and `explain` in search requests, with rescore and score-script explanations, and search profiling (`profile: true`): query trees, collectors, rescorers, fetch sub-phases and the DFS phase of knn searches, the `dfs_query_then_fetch` search type, term statistics summed across shards, explanations of function_score, span, intervals and combined_fields queries, `bbq_hnsw` and `bbq_flat` dense_vector fields (binarized vectors indexed, merged and searched), dense_vector dims set by the first document with their default index options, float arrays mapped dynamically as dense_vector fields, and ingest pipelines stored, listed and deleted (`PUT`, `GET` and `DELETE /_ingest/pipeline`), with if_version, created and modified dates and the pipeline limits, and run at index time (the `pipeline` parameter, `index.default_pipeline` and `index.final_pipeline`) with `ingest_took`, `executed_pipelines` and the ingest statistics, snapshotted and restored with the global state, the default snapshot repository setting (`repositories.default_repository`), the resolve index API (`GET /_resolve/index`), and the `_source` mapper's `enabled`, `includes` and `excludes` and the disabled source mode, with the recovery source kept and pruned by merges as Elasticsearch does, the `index.mapping.nested_objects.limit` and `index.mapping.array_objects.limit` settings, the `distance_feature` query, `now` in the date math of search, count and explain queries, the indices segments API (`GET /_segments`), response filtering (`filter_path`), the data stream lifecycle in templates, the `geo_bounding_box` and `geo_distance` queries, the `_geo_distance` sort and the `geo_bounds` and `geo_centroid` aggregations, the `geohash_grid` and `geotile_grid` aggregations and the geo_point `null_value`, the ingest simulate API (`/_ingest/_simulate`), the resolve cluster API (`GET /_resolve/cluster`) and voting configuration exclusions, the `extended_stats` and `weighted_avg` aggregations, runtime fields evaluated in search (the mapping's and the request's `runtime_mappings`; keyword, long, double, date, ip and boolean runtime fields, scripted or read from `_source`, in queries and the `fields` option), HNSW graphs of every vector format at flush (int8, int4 and bbq quantized, bit and bfloat16 vectors, index-sorted indices), searched through the quantized scorers, with the dense_vector off-heap sizes in the node and index statistics, HNSW graphs built by merges for every vector format (Lucene's incremental graph merger, scored on the quantized vectors of the int8, int4 and bbq types, byte-identical to Elasticsearch's), vector fields merged in index-sorted indices, knn graph searches of vectors inside nested objects (each parent's best vector, as Lucene's diversifying collector keeps it), dense_vector fields in `docvalue_fields` (as arrays or base64 `binary`), the `lookup` query vector builder in knn searches and queries, `dynamic: runtime` (unmapped values become runtime fields, kept for synthetic source), `_source.mode` in mappings accepted as the no-op it is in 9.x indices, the `cardinality` aggregation, the `percentiles`, `percentile_ranks` and `median_absolute_deviation` aggregations over a port of Elasticsearch's t-digest, rank_feature and rank_features fields with the rank_feature query, the rescorer retriever, the composite aggregation, the pipeline aggregations (`avg_bucket`, `sum_bucket`, `max_bucket`, `min_bucket`, `stats_bucket`, `extended_stats_bucket`, `percentiles_bucket`, `derivative`, `cumulative_sum`, `serial_diff` and `bucket_sort`), the `filter`, `filters`, `global` and `missing` aggregations and aggregation `meta`, the `range`, `date_range`, `ip_range`, `geo_distance` and `ip_prefix` aggregations, the `nested` and `reverse_nested` aggregations, bucket orders on sub-aggregation paths, the terms `value_type` and `missing` values of the metric aggregations, Painless arrays of primitives, the `bucket_script`, `bucket_selector` and `moving_fn` aggregations, the validate query API, the kNN search API, the shard stores API, the search shards API, node removal prevalidation, the more_like_this query, terms lookups, the search body's `post_filter`, `force_synthetic_source` on get, mget and search, dense_vector fields under synthetic source, index settings with their defaults (`include_defaults` on the get settings and get index APIs), scaled_float fields, token_count fields, highlighting in the inner hits of nested queries and on stored fields, completion multi-fields under a completion field, queries on the `_index` and `_index_mode` fields, the segments of time-based indices searched newest `@timestamp` first, geo_point fields fetched by the `fields` option as GeoJSON, WKT or WKB, field aliases, keyword values over `ignore_above` kept for synthetic source in binary doc values under the time series doc values format, date math in index names (`<logs-{now/d{yyyy.MM.dd|+01:00}}>`) when creating, searching, writing to and updating indices, date formats in the root, English, French and German locales, with the texts each prints and parses on Elasticsearch, `batched_reduce_size` on searches, with the number of reduce phases Elasticsearch reports, numeric formats (Java DecimalFormat patterns) in doc value fields and in the metric aggregations, numeric formats in terms, histogram and range keys and in every pipeline aggregation that takes one, stats aggregations over dates they cannot print failing as Elasticsearch fails them, queries on indexed match_only_text fields with their phrases confirmed against the field's values, interval and combined_fields queries on match_only_text fields, and their phrases under synthetic source read from a keyword parent, knn queries inside a knn query's filter, filter aggregations under nested aggregations built at their nested level, aggregations on match_only_text doc values, match_only_text fields without doc values under synthetic source, text fields keeping their synthetic source copies in binary doc values under the time series doc values format, search_as_you_type fields, with their shingle and prefix subfields and the queries routed to them, text fields' `index_prefixes` and `index_phrases` sub-fields and the prefix and phrase queries they answer, `search.allow_expensive_queries`, with the refusals of the queries that read every document, indices without sequence numbers (`index.disable_sequence_numbers`), and the `geo_shape` query on `geo_point` fields, its polygons split at the dateline, the `X-elastic-product` and `date` response headers that the official clients check, deprecation `Warning` headers, sent as Elasticsearch sends them for the deprecated parameters, fields, templates and settings this node serves, the dot-prefix index-name validation, the `index.priority` setting, index wildcards and indices options in cluster health, static index settings (analysis, codec) on closed indices and with `?reopen=true`, `GET /_features`, `POST /{index}/_delete_by_query` (conflicts, max_docs, throttling, cancellation and task status), `POST /{index}/_update_by_query` (sources reindexed as stored, with pipelines), `POST /_reindex` (local sources over a point in time, with the destination's routing, op_type, versioning and pipelines), and scripts in `_update_by_query` and `_reindex` (the `ctx` map of the source and its checked metadata; `op` noop and delete; a reindex script's index, id, version and routing), and scripts in the update API and bulk update items (scripted updates and upserts over the ordered stored source, the lenient `op`, delete through an update), with the self-reference check on every script's source, and slices in `_delete_by_query`, `_update_by_query` and `_reindex` (given or auto, a worker per slice, their statuses merged), and `wait_for_completion=false` on them, with task results stored in `.tasks` and read back by `GET /_tasks/{task_id}`, and the rethrottle APIs that change a running one's requests per second, and reindex from a remote cluster (a point in time or a scroll by the remote's version, retries of rejected searches, the remote error shapes), time_series_dimensions on flattened fields, the hot threads parameters, and data stream templates, validated and simulated as for a backing index, and data streams created, listed, deleted and written to, created on demand by bulk and index requests, and rolled over, at once or lazily on their next write, with data stream options from their templates and the options API, failure store indices made by rolling over their failure stores, failed documents redirected into their failure stores, failure stores enabled by name through the `data_streams.failure_store.enabled` cluster setting, the tsid of time_series data stream backing indices built while routing, from `index.dimensions`, time_series data streams, their backing indices given time ranges and dimensions by their templates, documents written to the backing index their timestamp falls in, and the write index end time moved forward as time passes, data stream aliases, added and removed through the aliases APIs or by a data stream template, with a filter per data stream, searched, written to through their write data stream and listed by the alias APIs, ingest pipelines that run their processors (set, fail, pipeline and reroute, with on_failure handling and Mustache variable templates), documents sent on to other indices and their pipelines, and pipeline failures recorded in failure store documents, and time series dimensions inherited from pass-through objects, by their mapped and dynamic fields, and data stream stats, the modify data stream API, and backing indices deleted through the delete index API, and the data stream lifecycle API (get, put, delete, explain) and the global retention settings, and the data stream mappings API, with rollover applying a data stream's own mappings, and migrating an alias to a data stream, with data streams reported with their maximum timestamp, and the index disk usage API, and the remote cluster info API, and the data stream settings API, with a data stream's own settings merged into rollover and simulated templates, and REST API version 8 compatibility, served by the current handlers with the differences kept for that version, and the sampler, diversified_sampler, significant_terms, significant_text, top_hits, adjacency_matrix and rare_terms aggregations, the search `preference` parameter, named time zones (`Europe/Berlin`) in date_histogram, composite and date_range, the `time_zone` of the range and query_string queries, the `matrix_stats` aggregation, the `scripted_metric` aggregation, with its allow-list settings, stored scripts (`_scripts`) with the `_script_context` and `_script_language` APIs, and Painless maps in Java's iteration order, with their keySet, values and entrySet views, `_termStats` in score scripts, the term statistics of the scored query's terms, the script field API over fields without doc values (read from `_source`), `_version` and `_seq_no`, and Elasticsearch's `all shards failed` error with its shard failures, Painless java.time values (dates as ZonedDateTime, from doc values or `_source`), `StringBuilder`, `IPAddress` and ip doc values, runtime fields read from scripts, geo_point values (`GeoPoint`, doc values, runtime fields), text, match_only_text and flattened doc values, `Float` statics, partial results of a fetch phase failing on some shards, and the search timeout, which Painless scripts poll, with `System.currentTimeMillis`, the script query, the `_script` sort, the `terms_set` query, Painless lambdas with the Augmentation methods that take them, the painless execute API, and dense vectors in Painless scripts (doc values, the field API and DenseVector), primitive arrays and try/catch, scripts in the terms and numeric metric aggregations, the script filter in intervals queries, randomScore and the geo and date decay functions in score scripts, functional interface methods called on lambdas, highlighting through function_score and script_score queries, binary doc values in scripts as BytesRef and ByteBuffer values, and the write field API of update scripts, with iterators that fail fast as the JDK's do, composite runtime fields in searches, scripts that read the keyword columns of the columnar index modes, Painless scripts that use java.util.stream (streams, collectors, Optional, primitive iterators and spliterators), and lookup runtime fields, whose values are fields looked up in another index, the search `fields` option's include_unmapped on indices with nested objects, and the index setting index.query.parse.allow_unmapped_fields, which makes queries, sorts, aggregations and knn on unmapped fields fail; regular expressions in Painless on a new clean-room engine for java.util.regex (cr-java-regex): regex literals and their compile errors, the `=~` and `==~` operators, Pattern and Matcher, `replaceAll` and `replaceFirst` given a function, and the regex limit's circuit breaker; String[] arrays in Painless with `splitOnToken` and `Pattern.split`, with the JDK's measured case-insensitive matching rules for character classes; `search.max_buckets`, counted in the final reduce of every bucket aggregation; `index.slice.enabled` with the `_slice` routes answered as a release build answers them; partial results for shards that fail their query phase, with `search.default_allow_partial_results` honoured; YAML responses, written as the reference's YAML generator writes them; the auto_date_histogram aggregation; the variable_width_histogram aggregation; the random_sampler aggregation, and aggregations and sorts on _ignored; the time_series aggregation; the capabilities API; the vectordb modes on index creation with their dense_vector defaults, terms over a field that is a long in one index and a double in another, and the columnar ignore_above in fields and intervals refusal order; histograms over range fields and with missing, top_hits under a nested aggregation, and MovingFunctions in the painless execute API; and creating a system index through the create index API, forcemerge as a stored task, runtime fields in field capabilities, snapshot restore over an open index, intervals over text without positions, the nodes info aggregations registry, and vectors in a forced synthetic source; and the lowercase, uppercase, trim, urldecode, bytes, gsub, split, join, sort, append, remove, rename, dissect and drop ingest processors, and dropped documents answered as noops; and the ingest script processor and conditional processors (`if`), pipelines on the upsert documents of bulk updates, and java.util.Collections in Painless; and the simulate pipeline API, plain and verbose; and the convert, json, csv, kv, uri_parts, dot_expander, terminate and foreach ingest processors; and the date, date_index_name, community_id and recover_failure_document ingest processors, and keySet, values, entrySet and copies of ctx in ingest scripts; the user_agent, fingerprint and network_direction ingest processors; search templates (search, render and multi-search) with a full Mustache template engine; the grok ingest processor, with a clean-room engine for its Oniguruma regex syntax; the mapping and pattern_replace char filters, with offsets mapped back to the original text; the html_strip char filter and ingest processor, ported from Lucene's HTML scanner; 24 more token filters of analysis-common, language normalizers among them; the analysis-common tokenizers (path_hierarchy, pattern, simple_pattern, char_group, classic, uax_url_email and others) and the classic filter, on a JFlex scanner shared with the standard tokenizer; the 30 Snowball stemmers, translated from Lucene's generated Java, with the snowball and stemmer token filters; language analyzers for 16 languages on the Snowball stemmers, the snowball, fingerprint, pattern and chinese analyzers, and every named stop word set; Lucene's own stemmers (light, minimal, KStem, RSLP and others for 33 stemmer languages), the stem filters and the 17 remaining stemming language analyzers, with Elasticsearch's deprecation warnings for the removed stemmers; the word delimiter, CJK bigram, common grams, flatten graph, min hash and dictionary decompounder filters, the cjk analyzer, stemmer_override and keyword_repeat; the multiplexer filter, on a port of Lucene's ConditionalTokenFilter; the condition and predicate_token_filter filters, on a painless analysis script context; the delimited_payload filter, with payloads in the postings and term vectors; the nodes info API lists the modules whose features the node serves; grok and dissect in runtime field scripts; runtime fields in aggregations, sorts and docvalue_fields; geo_point runtime fields in geo queries, the geo_distance sort and fetch, distance_feature on runtime fields, and params._fields in scripts; index-time field scripts, the `script` mapping parameter; highlighting, simple_query_string and fuzzy queries on runtime fields, and runtime fields over synthetic source; geo_point multi-fields, the en-US date locale, and the flexible ingest field access pattern; the ranking evaluation API, the version script sort, metadata getNow in scripts, and the pipelines of a lazily rolled-over data stream; the field name length limit; the normalize_for_stream ingest processor of ingest-otel; the streams APIs with their write checks, and the reindex management APIs; the join field of parent-join, with its parent id fields; the parent_id, has_child and has_parent queries and the children and parent aggregations of parent-join; the inner hits of has_child and has_parent queries; Lucene expressions and the expression script engine of lang-expression; the bitmap module, its bitmap_terms query and roaring_bitmap aggregation over a clean-room Roaring bitmap codec, and integer and long index_terms; the percolator module, its percolator field (stored queries serialized as the transport layer writes them) and percolate query with matched slots and named queries; the percolator's QueryAnalyzer, which indexes the terms, ranges and minimum_should_match each stored query needs, as Elasticsearch does; percolator stored queries of match_phrase_prefix, match_bool_prefix, multi_match, simple_query_string, combined_fields and fuzzy; the boosting query, scored and explained as Elasticsearch does it; the wrapper query, its base64 source read as JSON or Smile; the random_sampling query, and percolator stored span queries; percolator stored script, terms_set and distance_feature queries; percolator stored function_score queries, and named stored queries indexed as Elasticsearch indexes them; percolator stored script_score, random_sampling and rank_feature queries, with rank features percolated as Elasticsearch's MemoryIndex reads them; percolator stored geo_bounding_box, geo_distance and geo_shape queries, written as Elasticsearch writes them; percolator stored parent_id and bitmap_terms queries; percolator stored intervals queries, analyzed as Elasticsearch analyzes them; percolator stored more_like_this queries of like and unlike texts; highlighting of percolated documents; explanations of percolate queries; the percolate query's candidate query; percolator queries reading unmapped fields as text; percolator queries with terms lookups and indexed shapes; more_like_this of documents in percolator queries; wildcard, prefix, regexp and term range queries named as Elasticsearch names them in explanations and profiles; aggregations profiled as Elasticsearch profiles its aggregators, for terms, histogram, the metrics, cardinality and the single-bucket aggregations; date histograms profiled as Elasticsearch profiles them, as range aggregations over fixed rounding points or as plain histograms; the cluster setting that turns off filter-by-filter aggregation; filter and filters aggregations profiled as Elasticsearch profiles them, filter by filter or not, with their filters in the query profile; range, date_range and geo_distance aggregations profiled as Elasticsearch profiles them; the sub-aggregations a terms aggregation defers profiled on the segments it recorded documents in, as Elasticsearch replays them; geohash_grid, geotile_grid, ip_prefix, ip_range, rare_terms, variable_width_histogram and adjacency_matrix aggregations profiled as Elasticsearch profiles them, the adjacency matrix filters in the query profile; diversified_sampler aggregations profiled as Elasticsearch profiles them; the main query of a size-0 search profiled with the scorer its aggregations collect through, and compatible filters advanced as Elasticsearch advances them; significant_text aggregations profiled as Elasticsearch profiles them, with the significance background counts in the query profile; top_hits aggregations profiled as Elasticsearch profiles them, with each bucket's fetch profile and the scores they read; dense_vector fields in the columnar index modes and the vectordb_columnar mode, with its random-access `_id` column and smaller string chunks; field usage statistics; logsdb indices routed on their sort fields, and knn queries over nested vectors filtered by a prefix; nested objects and sparse_vector in the columnar index modes; red indices, whose primaries stay unassigned under allocation enable or failed starts; snapshots and restores of data streams; action.auto_create_index as a dynamic cluster setting; bit vectors in scripts; past time series backing indices for time_series data streams; profiling of has_child and has_parent queries; analysis files read from the node's config directory; user agent regex files from it; the node's elasticsearch.yml; completion inputs with synonyms; the node.processors setting; the percolator and user-agent modules listed in nodes info; and java.math.BigInteger in Painless, on a clean-room crate, with source integers beyond a long passed to scripts as BigInteger values; java.math.BigDecimal, MathContext and RoundingMode in Painless; the raw source a response embeds written again token by token under filter_path and pretty, as Elasticsearch does; and the HTTP server bound from http.port, network.host and the other host settings on the machine's interfaces, on a clean-room java.net crate; the registered_domain ingest processor over the public suffix list Elasticsearch bundles; and the hdr method of the percentiles and percentile_ranks aggregations over a port of the HdrHistogram library; and plugins, loaded from the node's home as Elasticsearch loads them, with a plugin command that installs them, the first one mapper-size, which records each document's source size in the `_size` field; and the mapper-murmur3 plugin, whose murmur3 field type keeps a hash of each value for cardinality and other aggregations; and the index store type, accepted and checked as Elasticsearch checks it, with the store-smb plugin's SMB store types; and the mapper-annotated-text plugin, with the annotated highlighter and a clean-room java.net URL codec; and the analysis-smartcn plugin, with Lucene's Smart Chinese segmenter ported; and the analysis-nori plugin, with Lucene's Korean tokenizer and its dictionary ported; and the node's keystore in Elasticsearch's format, with the reload secure settings API; and the transport layer, its port bound and its TCP handshake answered as Elasticsearch answers it; and the transport statistics and TransportService's handshake, with which an Elasticsearch node connects to this one as a remote cluster; and a sniff-mode remote cluster connecting to the node; and the node's own remote cluster connections, in sniff and proxy mode; and cross-cluster search with this node as the remote cluster; and cross-cluster search with this node as the coordinator; and cross-cluster search statistics in `GET /_cluster/stats`, the remote clusters' included; and the master's cluster-state update queue with the node stats `discovery` section; and the wire forms of index metadata, the routing table and cluster blocks; and the whole cluster metadata on the transport protocol, with templates and data streams; and Elasticsearch nodes joining this node as their master and following the states it publishes; and the master node actions joined nodes forward: cluster health, index creation and deletion, mapping and settings updates; and aliases, index opening and index closing for the nodes that joined this node (24bfddc); and this node's allocation statistics and node information for those nodes, whose `_nodes` now lists it (435750a); and this node's statistics for those nodes, whose `_cat/nodes` now lists it (4621c79); and document reads by id and multi get from those nodes on this node's shards (7e01e10); and writes, deletes, bulk requests and refreshes from those nodes on this node's shards, compressed transport messages included (25ef42a); and updates from the nodes that joined this node on this node's shards, single and in bulk requests (ea600eb); and searches from the nodes that joined this node over this node's shards: the batched query, fetch and free context phases (31c149b); and sorted searches from the nodes that joined this node: field and score sorts and the can-match phase (c385b65)*

*Since then: aggregations for joined nodes (d742a43); and histogram, date histogram, filter and extended stats aggregations for joined nodes (c21d83d); and range and date range aggregations for joined nodes (65e71b9); and cardinality aggregations for joined nodes, byte-identical to Elasticsearch's (d6752ed); and percentiles, percentile ranks and median absolute deviation for joined nodes (52e02b8); and hdr percentiles for joined nodes (d467a70); and top hits aggregations for joined nodes (5da4d62); and highlighting for joined nodes (c5c481d); and every percolator query builder for joined nodes (7a14f23); and search_after and script fields for joined nodes (bd7d98e); and hit explanations for joined nodes (8c6bb70); and pipeline aggregations for joined nodes (3dd1f03); and rescoring for joined nodes (8ae08c4); and field collapsing for joined nodes (6d5aac5); and term suggestions for joined nodes (3dd0f32); and nested and sampler aggregations for joined nodes (3ed43ed); and weighted_avg and adjacency_matrix aggregations for joined nodes (b358506); and composite aggregations for joined nodes (c811603); and IP and geo aggregations for joined nodes (d98c716); and significant_terms and significant_text for joined nodes (e6d84e9); and rare_terms for joined nodes (737678f); and matrix_stats for joined nodes (bf1e951); and auto_date_histogram for joined nodes (d61f952); and variable_width_histogram for joined nodes (d2ead44); and random_sampler for joined nodes (622bb1c); and scripted_metric for joined nodes (dd3b1e8); and time_series, children and parent for joined nodes (121a2ef); and shard failures and explanations for cross-cluster searches of this node (f0a3107); and cross-cluster searches of this node without minimized round trips (9d9661b); and the query phase of a node's one shard for cross-cluster and joined searches (a604d6b).*

| Measure | Value |
|---|---|
| Elasticsearch YAML REST tests passed | **2,572 of 2,600 (98.9%)**, run on c385b65 against a live 9.6.0 reference; history in [TESTING.md](TESTING.md) |
| Milestones | M0 (format layer) done · M1 (single node) in progress · M2 to M6 not started |
| Code | 16 crates, about 521,000 lines of Rust |
| Feature matrix | 177 components: 81 direct ports of AGPL code, 5 Apache ports, 16 OpenSearch ports, 65 clean-room, 10 out of scope ([FEATURE_MATRIX.yaml](FEATURE_MATRIX.yaml)) |

YAML conformance over time (full table in [TESTING.md](TESTING.md)):

| Date | Build | Passed |
|---|---|---|
| 2026-12-17 | before the REST router | 79 (3.0%) |
| 2026-12-17 | multi-shard indices and multi-target search | 202 (7.8%) |
| 2026-12-17 | close and open | 315 (12.1%) |
| 2026-12-17 | index templates applied at index creation | 379 (14.6%) |
| 2026-12-18 | update API | 433 (16.7%) |
| 2026-12-18 | knn search | 504 (19.4%) |
| 2026-12-18 | the `fields` option of search | 561 (21.6%) |
| 2026-12-18 | force merge and natural merges | 565 (21.8%) |
| 2026-12-18 | quantized-vector merges, bfloat16 vectors | 647 (24.9%) |
| 2026-12-18 | search sort, the can_match pre-filter | 651 (25.1%) |
| 2026-12-18 | numeric term, terms and range queries | 667 (25.7%) |
| 2026-12-18 | date formats | 673 (25.9%) |
| 2026-12-18 | synthetic _source | 702 (27.1%) |
| 2026-12-18 | nested objects | 735 (28.3%) |
| 2026-12-19 | index sorting | 737 (28.4%) |
| 2026-12-19 | auto-expanding replicas, rebalance setting | 739 (28.5%) |
| 2026-12-19 | index modes standard and lookup, search limits | 748 (28.8%) |
| 2026-12-19 | dynamic templates, early search validation | 752 (29.0%) |
| 2026-12-19 | external versioning, get field mapping | 769 (29.6%) |
| 2026-12-19 | query boosts, constant_score, dis_max, named queries | 783 (30.2%) |
| 2026-12-19 | search stored_fields and docvalue_fields | 797 (30.7%) |
| 2026-12-19 | get and mget stored_fields | 807 (31.1%) |
| 2026-12-19 | prefix, wildcard and regexp queries | 818 (31.5%) |
| 2026-12-19 | standard and knn retrievers, terminate_after, min_score | 835 (32.2%) |
| 2026-12-19 | time series doc-values format, ZSTD codecs | 836 (32.2%) |
| 2026-12-19 | doc-values-only queries, ip queries | 846 (32.6%) |
| 2026-12-19 | time_series settings and mappings | 884 (34.1%) |
| 2026-12-19 | documents of time_series indices | 923 (35.6%) |
| 2026-12-19 | time_series search, terms order | 939 (36.2%) |
| 2026-12-19 | date_nanos | 951 (36.6%) |
| 2026-12-19 | ES812 postings (a disk-format change) | 951 (36.6%) |
| 2026-12-19 | total fields limit | 956 (36.8%) |
| 2026-12-19 | synthetic_source_keep arrays | 974 (37.5%) |
| 2026-12-19 | mapping parameter default settings | 976 (37.6%) |
| 2026-12-19 | logsdb index mode | 994 (38.3%) |
| 2026-12-20 | sub-aggregations | 1001 (38.6%) |
| 2026-12-20 | histogram and date_histogram | 1002 (38.6%) |
| 2026-12-20 | cluster state and nodes info | 1029 (39.7%) |
| 2026-12-20 | desired nodes | 1072 (41.3%) |
| 2026-12-20 | field capabilities | 1096 (42.2%) |
| 2026-12-20 | term vectors | 1099 (42.4%) |
| 2026-12-20 | waiting for active shard copies | 1107 (42.7%) |
| 2026-12-20 | required routing | 1110 (42.8%) |
| 2026-12-20 | translog index settings | 1113 (42.9%) |
| 2026-12-20 | cluster settings API | 1116 (43.0%) |
| 2026-12-20 | `match_only_text` and synonyms management APIs | 1166 (44.9%) |
| 2026-12-20 | index statistics | 1210 (46.6%) |
| 2026-12-20 | cat APIs | 1259 (48.5%) |
| 2026-12-20 | cat cluster APIs, recoveries, allocation | 1287 (49.6%) |
| 2026-12-20 | node statistics | 1312 (50.6%) |
| 2026-12-20 | custom analyzers | 1323 (51.0%) |
| 2026-12-20 | keyword normalizers | 1328 (51.2%) |
| 2026-12-20 | synonym filters with inline rules, synonym queries | 1328 (51.2%) |
| 2026-12-20 | synonym sets | 1344 (51.8%) |
| 2026-12-20 | flattened field type | 1357 (52.3%) |
| 2026-12-20 | intervals query | 1382 (53.3%) |
| 2026-12-20 | match options, match_bool_prefix, fuzzy query | 1389 (53.5%) |
| 2026-12-20 | match_phrase_prefix | 1389 (53.5%) |
| 2026-12-20 | multi_match | 1398 (53.9%) |
| 2026-12-20 | combined_fields | 1399 (53.9%) |
| 2026-12-20 | simple_query_string | 1399 (53.9%) |
| 2026-12-20 | query_string | 1411 (54.4%) |
| 2026-12-20 | query parse checks | 1411 (54.4%) |
| 2026-12-20 | span queries | 1411 (54.4%) |
| 2026-12-20 | flattened mapped sub-fields and synthetic source | 1423 (54.8%) |
| 2026-12-21 | subobjects false and passthrough objects | 1442 (55.6%) |
| 2026-12-21 | range field types and date math | 1460 (56.3%) |
| 2026-12-21 | cluster statistics and search usage | 1474 (56.8%) |
| 2026-12-21 | search highlighting | 1480 (57.0%) |
| 2026-12-21 | sentence and word fragments | 1496 (57.6%) |
| 2026-12-21 | the plain highlighter | 1512 (58.3%) |
| 2026-12-21 | the fvh highlighter | 1518 (58.5%) |
| 2026-12-21 | n-grams, english and unified matched_fields | 1521 (58.6%) |
| 2026-12-21 | the unified highlighter's term extraction mode | 1525 (58.8%) |
| 2026-12-21 | nested vectors, nested fields and inner hits | 1541 (59.4%) |
| 2026-12-21 | nested and filtered knn searches | 1582 (61.0%) |
| 2026-12-21 | the dense_vector query | 1605 (61.8%) |
| 2026-12-21 | completion fields | 1606 (61.9%) |
| 2026-12-21 | the completion suggester | 1615 (62.2%) |
| 2026-12-21 | text field data | 1643 (63.3%) |
| 2026-12-21 | global ordinals | 1647 (63.5%) |
| 2026-12-21 | text field data aggregations | 1647 (63.5%) |
| 2026-12-21 | scroll | 1664 (64.1%) |
| 2026-12-21 | sliced scroll | 1667 (64.2%) |
| 2026-12-21 | terms options | 1667 (64.2%) |
| 2026-12-21 | include/exclude, boolean terms | 1667 (64.2%) |
| 2026-12-21 | multi-search | 1674 (64.5%) |
| 2026-12-21 | point in time | 1680 (64.7%) |
| 2026-12-21 | completion context mappings | 1686 (65.0%) |
| 2026-12-21 | typed_keys and the term suggester | 1687 (65.0%) |
| 2026-12-21 | shingle token filter | 1687 (65.0%) |
| 2026-12-21 | the phrase suggester | 1691 (65.2%) |
| 2026-12-21 | `copy_to` | 1706 (65.7%) |
| 2026-12-21 | field collapsing | 1723 (66.4%) |
| 2026-12-21 | `version`, `seq_no_primary_term` | 1728 (66.6%) |
| 2026-12-21 | knn `rescore_vector` | 1737 (66.9%) |
| 2026-12-21 | cluster allocation explain | 1762 (67.9%) |
| 2026-12-21 | health report | 1773 (68.3%) |
| 2026-12-21 | snapshot repositories | 1783 (68.7%) |
| 2026-12-21 | listing, creating and deleting snapshots | 1801 (69.4%) |
| 2026-12-21 | restoring snapshots | 1804 (69.5%) |
| 2026-12-21 | snapshot status and clone | 1808 (69.7%) |
| 2026-12-21 | restoring the global state of snapshots | 1808 (69.7%) |
| 2026-12-21 | the cluster reroute API | 1814 (69.9%) |
| 2026-12-22 | the desired balance API | 1825 (70.3%) |
| 2026-12-22 | rescore | 1826 (70.4%) |
| 2026-12-22 | the shard request cache | 1826 (70.4%) |
| 2026-12-22 | `_cat/nodes` and the task manager | 1835 (70.7%) |
| 2026-12-22 | thread pools | 1837 (70.8%) |
| 2026-12-22 | circuit breakers | 1840 (70.9%) |
| 2026-12-22 | the cluster info API | 1847 (71.2%) |
| 2026-12-22 | indexing pressure | 1849 (71.3%) |
| 2026-12-22 | pass-through aliases | 1849 (71.3%) |
| 2026-12-22 | HNSW graphs | 1849 (71.3%) |
| 2026-12-22 | columnar index modes' settings and mappings | 1865 (71.9%) |
| 2026-12-22 | documents in the columnar index modes | 1901 (73.3%) |
| 2026-12-22 | aggregations over columnar keyword columns | 1901 (73.3%) |
| 2026-12-22 | ip fields in the columnar index modes | 1921 (74.0%) |
| 2026-12-22 | columnar index sorting and the `_id` mode | 1934 (74.5%) |
| 2026-12-22 | text doc values and columnar text | 1952 (75.2%) |
| 2026-12-22 | columnar prefix_properties and dynamic strings | 1971 (76.0%) |
| 2026-12-22 | the columnar failure column and keyword multi-fields | 1983 (76.4%) |
| 2026-12-22 | the `columnar_stored` source mode | 1994 (76.8%) |
| 2026-12-22 | match_only_text doc values | 2006 (77.3%) |
| 2026-12-22 | flattened binary doc values | 2013 (77.6%) |
| 2026-12-22 | geo_point and nested synthetic source | 2030 (78.2%) |
| 2026-12-22 | sparse_vector fields | 2042 (78.7%) |
| 2026-12-22 | indices_boost, the diversify retriever | 2059 (79.3%) |
| 2026-12-22 | function_score queries | 2065 (79.6%) |
| 2026-12-22 | Painless score scripts | 2119 (81.7%) |
| 2026-12-22 | The script rescorer, script fields | 2124 (81.8%) |
| 2026-12-22 | Runtime fields in mappings | 2138 (82.4%) |
| 2026-12-22 | Rollover over aliases | 2152 (82.9%) |
| 2026-12-22 | Index shrink, split and clone | 2163 (83.4%) |
| 2026-12-22 | Index allocation filters, merge scheduler settings | 2172 (83.7%) |
| 2026-12-22 | Partitioned routing, `_routing` doc values | 2183 (84.1%) |
| 2026-12-22 | The explain API, `explain` in searches | 2190 (84.4%) |
| 2026-12-22 | Search profiling | 2203 (84.9%) |
| 2026-12-22 | `dfs_query_then_fetch` | 2204 (84.9%) |
| 2026-12-22 | Explanations of function_score, span, intervals and combined_fields queries | 2204 (84.9%) |
| 2026-12-22 | `bbq_hnsw` and `bbq_flat` vectors | 2238 (86.2%) |
| 2026-12-22 | dense_vector dims from the first document, dynamic dense_vector mapping | 2251 (86.7%) |
| 2026-12-22 | Ingest pipeline put, get and delete (snapshots regressed by 20, fixed next) | 2241 (86.4%) |
| 2026-12-22 | Ingest pipelines at index time, ingest in snapshots | 2266 (87.3%) |
| 2026-12-22 | Default repository setting, resolve index API | 2271 (87.5%) |
| 2026-12-23 | `_source` enabled, includes and excludes | 2276 (87.7%) |
| 2026-12-23 | Object limits, distance_feature, now in queries | 2290 (88.2%) |
| 2026-12-23 | Indices segments API | 2295 (88.4%) |
| 2026-12-23 | Response filtering | 2299 (88.6%) |
| 2026-12-23 | Data stream lifecycle in templates | 2303 (88.7%) |
| 2026-12-23 | Geo bounding box and distance queries | 2307 (88.9%) |
| 2026-12-23 | Geo distance sort, geo bounds and centroid | 2311 (89.1%) |
| 2026-12-23 | Geo grids, geo_point null_value | 2314 (89.2%) |
| 2026-12-23 | Ingest simulate API | 2322 (89.5%) |
| 2026-12-23 | Resolve cluster, voting config exclusions | 2335 (90.0%) |
| 2026-12-23 | extended_stats and weighted_avg aggregations | 2337 (90.1%) |
| 2026-12-23 | indices without sequence numbers | 2343 (90.3%) |
| 2026-12-23 | runtime fields in search | 2348 (90.5%) |
| 2026-12-23 | HNSW graphs of every format | 2357 (90.8%) |
| 2026-12-23 | HNSW graphs in merges | 2357 (90.8%) |
| 2026-12-23 | HNSW graphs in merges of quantized and bfloat16 vectors | 2357 (90.8%) |
| 2026-12-23 | sorted vector merges, nested graph searches | 2357 (90.8%) |
| 2026-12-23 | dense_vector doc values, lookup query vectors | 2367 (91.2%) |
| 2026-12-23 | dynamic runtime fields, _source.mode | 2374 (91.5%) |
| 2026-12-23 | cardinality aggregation | 2375 (91.5%) |
| 2026-12-23 | percentiles, percentile_ranks, median_absolute_deviation | 2378 (91.6%) |
| 2026-12-23 | rank_feature fields and query, rescorer retriever | 2383 (91.8%) |
| 2026-12-23 | composite aggregation | 2386 (91.9%) |
| 2026-12-23 | pipeline aggregations | 2386 (91.9%) |
| 2026-12-23 | filter, filters, global and missing aggregations | 2387 (92.0%) |
| 2026-12-23 | range, date_range and ip_range aggregations | 2388 (92.0%) |
| 2026-12-23 | geo_distance aggregation | 2388 (92.0%) |
| 2026-12-23 | ip_prefix aggregation | 2388 (92.0%) |
| 2026-12-23 | nested and reverse_nested aggregations | 2388 (92.0%) |
| 2026-12-23 | bucket orders on sub-aggregation paths | 2388 (92.0%) |
| 2026-12-23 | terms value_type and metric missing values | 2388 (92.0%) |
| 2026-12-23 | bucket_script and bucket_selector aggregations | 2388 (92.0%) |
| 2026-12-23 | moving_fn aggregation | 2388 (92.0%) |
| 2026-12-23 | validate query API | 2391 (92.1%) |
| 2026-12-23 | kNN search API, shard stores API | 2396 (92.3%) |
| 2026-12-23 | search shards API, node removal prevalidation | 2402 (92.6%) |
| 2026-12-23 | more_like_this query | 2406 (92.7%) |
| 2026-12-23 | terms lookup | 2409 (92.8%) |
| 2026-12-23 | post_filter | 2409 (92.8%) |
| 2026-12-23 | force_synthetic_source | 2412 (92.9%) |
| 2026-12-23 | dense_vector synthetic source | 2414 (93.0%) |
| 2026-12-23 | index setting defaults | 2418 (93.2%) |
| 2026-12-23 | scaled_float | 2420 (93.3%) |
| 2026-12-23 | token_count | 2422 (93.3%) |
| 2026-12-23 | inner hits highlighting, stored-field highlighting, completion multi-fields | 2430 (93.6%) |
| 2026-12-23 | queries on _index and _index_mode | 2434 (93.8%) |
| 2026-12-23 | time-based leaf sorter | 2437 (93.9%) |
| 2026-12-23 | geo_point in the fields option | 2439 (94.0%) |
| 2026-12-23 | field aliases | 2441 (94.1%) |
| 2026-12-23 | keyword ignore_above copies in binary doc values | 2443 (94.1%) |
| 2026-12-23 | date math in index names | 2446 (94.3%) |
| 2026-12-23 | date locales | 2447 (94.3%) |
| 2026-12-23 | batched_reduce_size | 2449 (94.4%) |
| 2026-12-23 | numeric formats | 2450 (94.4%) |
| 2026-12-23 | numeric formats in bucket keys and pipelines | 2450 (94.4%) |
| 2026-12-23 | match_only_text queries | 2450 (94.4%) |
| 2026-12-23 | match_only_text intervals and combined_fields | 2450 (94.4%) |
| 2026-12-24 | knn queries in knn filters | 2456 (94.6%) |
| 2026-12-24 | match_only_text synthetic source copies | 2456 (94.6%) |
| 2026-12-24 | search_as_you_type fields | 2456 (94.6%) |
| 2026-12-24 | text index_prefixes and index_phrases | 2459 (94.8%) |
| 2026-12-24 | search.allow_expensive_queries | 2460 (94.8%) |
| 2026-12-24 | geo_shape query on geo_point fields | 2465 (95.0%) |
| 2026-12-24 | geo_shape polygons split at the dateline | 2465 (95.0%) |
| 2026-12-24 | X-elastic-product response header | 2465 (95.0%) |
| 2026-12-24 | deprecation Warning headers | 2468 (95.1%) |
| 2026-12-24 | dot-prefix validation, more deprecation warnings | 2471 (95.2%) |
| 2026-12-24 | static index settings, GET /_features | 2477 (95.5%) |
| 2026-12-24 | delete by query | 2477 (95.5%) |
| 2026-12-24 | update by query | 2477 (95.5%) |
| 2026-12-24 | reindex | 2477 (95.5%) |
| 2026-12-24 | update by query and reindex scripts | 2477 (95.5%) |
| 2026-12-24 | update API scripts | 2477 (95.5%) |
| 2026-12-24 | slices in the by-query APIs and reindex | 2477 (95.5%) |
| 2026-12-24 | wait_for_completion=false and stored task results | 2477 (95.5%) |
| 2026-12-24 | rethrottling running reindex and by-query tasks | 2477 (95.5%) |
| 2026-12-25 | reindex from a remote cluster | 2477 (95.5%) |
| 2026-12-25 | flattened dimensions, hot threads parameters | 2482 (95.6%) |
| 2026-12-25 | data stream templates | 2488 (95.9%) |
| 2026-12-25 | data streams: create, get, delete | 2488 (95.9%) |
| 2026-12-25 | writes to data streams | 2488 (95.9%) |
| 2026-12-25 | data stream rollover | 2488 (95.9%) |
| 2026-12-25 | lazy data stream rollover | 2488 (95.9%) |
| 2026-12-25 | data stream options | 2490 (96.0%) |
| 2026-12-25 | failure store indices | 2490 (96.0%) |
| 2026-12-25 | failure store redirection | 2490 (96.0%) |
| 2026-12-25 | the failure store cluster setting, the tsid built while routing | 2490 (96.0%) |
| 2026-12-25 | time_series data streams | 2490 (96.0%) |
| 2026-12-25 | data stream aliases | 2490 (96.0%) |
| 2026-12-25 | ingest processors | 2490 (96.0%) |
| 2026-12-25 | pass-through dimensions | 2490 (96.0%) |
| 2026-12-25 | data stream stats and modify | 2490 (96.0%) |
| 2026-12-25 | data stream lifecycle API | 2490 (96.0%) |
| 2026-12-25 | data stream mappings API | 2490 (96.0%) |
| 2026-12-25 | migrate to data stream | 2490 (96.0%) |
| 2026-12-25 | index disk usage, remote info | 2497 (96.2%) |
| 2026-12-25 | data stream settings | 2498 (96.3%) |
| 2026-12-25 | REST API version 8 compatibility | 2506 (96.6%) |
| 2026-12-26 | sampler, diversified_sampler and significant_terms aggregations | 2507 (96.6%) |
| 2026-12-26 | significant_text aggregation | 2507 (96.6%) |
| 2026-12-26 | top_hits aggregation | 2507 (96.6%) |
| 2026-12-26 | adjacency_matrix and rare_terms aggregations | 2507 (96.6%) |
| 2026-12-26 | search preference, named time zones | 2507 (96.6%) |
| 2026-12-26 | range and query_string time_zone | 2507 (96.6%) |
| 2026-12-26 | matrix_stats aggregation | 2507 (96.6%) |
| 2026-12-26 | scripted_metric aggregation | 2507 (96.6%) |
| 2026-12-26 | stored scripts, script info APIs | 2509 (96.7%) |
| 2026-12-26 | Painless map order and views | 2509 (96.7%) |
| 2026-12-26 | `_termStats` in score scripts | 2509 (96.7%) |
| 2026-12-26 | Field API breadth, all-shards-failed errors | 2509 (96.7%) |
| 2026-12-26 | Painless java.time values, StringBuilder | 2509 (96.7%) |
| 2026-12-26 | Painless IPAddress, runtime fields in scripts | 2509 (96.7%) |
| 2026-12-26 | Painless geo_point values | 2509 (96.7%) |
| 2026-12-26 | Painless text doc values | 2509 (96.7%) |
| 2026-12-26 | Fetch partial results, flattened fields in scripts | 2509 (96.7%) |
| 2026-12-26 | Search timeout, script cancellation | 2509 (96.7%) |
| 2026-12-26 | Script query, `_script` sort | 2509 (96.7%) |
| 2026-12-26 | `terms_set` query | 2509 (96.7%) |
| 2026-12-26 | Painless lambdas | 2509 (96.7%) |
| 2026-12-26 | painless execute API | 2510 (96.7%) |
| 2026-12-26 | dense vectors in Painless scripts | 2510 (96.7%) |
| 2026-12-26 | aggregation scripts | 2510 (96.7%) |
| 2026-12-26 | intervals script filter | 2510 (96.7%) |
| 2026-12-26 | score script functions | 2510 (96.7%) |
| 2026-12-26 | functional interface methods, score query highlighting | 2510 (96.7%) |
| 2026-12-26 | binary doc values in scripts | 2510 (96.7%) |
| 2026-12-26 | write field API, fail-fast iterators | 2510 (96.7%) |
| 2026-12-26 | composite runtime fields in searches | 2510 (96.7%) |
| 2026-12-26 | scripts read columnar keyword columns | 2512 (96.8%) |
| 2026-12-26 | Painless streams | 2512 (96.8%) |
| 2026-12-26 | lookup runtime fields | 2514 (96.9%) |
| 2026-12-26 | include_unmapped with nested objects, allow_unmapped_fields | 2519 (97.1%) |
| 2026-12-26 | Painless regular expressions | 2519 (97.1%) |
| 2026-12-26 | Painless String[] arrays, regex case rules | 2519 (97.1%) |
| 2026-12-26 | search.max_buckets, release-build slice answers | 2519 (97.1%) |
| 2026-12-26 | Query-phase partial results | 2519 (97.1%) |
| 2026-12-26 | YAML responses | 2521 (97.1%) |
| 2026-12-26 | auto_date_histogram | 2521 (97.1%) |
| 2026-12-26 | variable_width_histogram | 2521 (97.1%) |
| 2026-12-26 | random_sampler | 2521 (97.1%) |
| 2026-12-26 | time_series | 2521 (97.1%) |
| 2026-12-26 | capabilities | 2522 (97.2%) |
| 2026-12-26 | vectordb creation, terms long/double, columnar fixes | 2526 (97.3%) |
| 2026-12-26 | range histograms, nested top_hits, MovingFunctions | 2526 (97.3%) |
| 2026-12-26 | system index creation, forcemerge tasks, open-index restore | 2535 (97.7%) |
| 2026-12-26 | string, split, join, sort, append, remove, rename, dissect and drop processors | 2535 (97.7%) |
| 2026-12-26 | script processor, conditionals, bulk upsert pipelines, Painless Collections | 2535 (97.7%) |
| 2026-12-27 | simulate pipeline API | 2535 (97.7%) |
| 2026-12-27 | convert, json, csv, kv, uri_parts, dot_expander, terminate, foreach | 2535 (97.7%) |
| 2026-12-27 | date, date_index_name, community_id, recover_failure_document | 2535 (97.7%) |
| 2026-12-27 | user_agent, fingerprint, network_direction | 2535 (97.7%) |
| 2026-12-27 | search templates, Mustache engine | 2535 (97.7%) |
| 2026-12-27 | grok processor, Oniguruma regex engine | 2535 (97.7%) |
| 2026-12-27 | mapping, pattern_replace char filters | 2535 (97.7%) |
| 2026-12-27 | html_strip char filter and processor | 2535 (97.7%) |
| 2026-12-27 | 24 token filters, language normalizers | 2535 (97.7%) |
| 2026-12-27 | analysis-common tokenizers, classic filter | 2535 (97.7%) |
| 2026-12-27 | Snowball stemmers, snowball and stemmer filters | 2535 (97.7%) |
| 2026-12-27 | 16 language analyzers, snowball, fingerprint, pattern, chinese | 2535 (97.7%) |
| 2026-12-27 | Lucene stemmers, stem filters, 17 language analyzers | 2535 (97.7%) |
| 2026-12-27 | word delimiters, CJK bigrams, common grams, min hash, decompounder | 2535 (97.7%) |
| 2026-12-27 | multiplexer filter | 2535 (97.7%) |
| 2026-12-27 | condition and predicate_token_filter | 2535 (97.7%) |
| 2026-12-27 | delimited_payload, payloads | 2535 (97.7%) |
| 2026-12-27 | modules in nodes info | 2535 (97.7%) |
| 2026-12-27 | grok, dissect in runtime fields (files missing) | 2535 (97.7%) |
| 2026-12-27 | runtime fields in aggregations, sorts, docvalue_fields | 2535 (97.7%) |
| 2026-12-27 | geo_point runtime fields, distance_feature | 2535 (97.7%) |
| 2026-12-27 | index-time field scripts | 2535 (97.7%) |
| 2026-12-27 | runtime fields in highlighting, synthetic source | 2535 (97.7%) |
| 2026-12-27 | geo_point multi-fields, ingest field access | 2536 (97.7%) |
| 2026-12-27 | ranking evaluation API | 2536 (97.7%) |
| 2026-12-27 | field name length limit (2,600 tests from here) | 2541 (97.7%) |
| 2026-12-27 | normalize_for_stream processor | 2541 (97.7%) |
| 2026-12-27 | streams, reindex management APIs | 2541 (97.7%) |
| 2026-12-27 | join field | 2541 (97.7%) |
| 2026-12-27 | parent_id, has_child, has_parent; children, parent aggs | 2541 (97.7%) |
| 2026-12-27 | has_child, has_parent inner hits | 2541 (97.7%) |
| 2026-12-27 | Lucene expressions | 2541 (97.7%) |
| 2026-12-27 | bitmap module, bitmap_terms, roaring_bitmap | 2542 (97.8%) |
| 2026-12-27 | percolator field, percolate query | 2542 (97.8%) |
| 2026-12-27 | percolator QueryAnalyzer | 2542 (97.8%) |
| 2026-12-27 | more percolator stored queries | 2542 (97.8%) |
| 2026-12-27 | boosting query | 2542 (97.8%) |
| 2026-12-27 | wrapper query | 2542 (97.8%) |
| 2026-12-27 | random_sampling query, span stored queries | 2542 (97.8%) |
| 2026-12-27 | script, terms_set, distance_feature stored queries | 2542 (97.8%) |
| 2026-12-27 | function_score stored queries | 2542 (97.8%) |
| 2026-12-27 | script_score, random_sampling, rank_feature stored queries | 2542 (97.8%) |
| 2026-12-27 | geo stored queries | 2542 (97.8%) |
| 2026-12-27 | parent_id and bitmap_terms stored queries | 2542 (97.8%) |
| 2026-12-27 | intervals stored queries | 2542 (97.8%) |
| 2026-12-27 | more_like_this stored queries | 2542 (97.8%) |
| 2026-12-27 | percolate highlighting | 2542 (97.8%) |
| 2026-12-27 | percolate explanations | 2542 (97.8%) |
| 2026-12-27 | percolate candidate query | 2542 (97.8%) |
| 2026-12-27 | unmapped fields as text in percolator queries | 2542 (97.8%) |
| 2026-12-28 | terms lookups and indexed shapes in percolator queries | 2542 (97.8%) |
| 2026-12-28 | more_like_this of documents in percolator queries | 2542 (97.8%) |
| 2026-12-28 | wildcard and prefix queries named as in Elasticsearch | 2542 (97.8%) |
| 2026-12-28 | aggregation profiles | 2542 (97.8%) |
| 2026-12-28 | date histogram profiles | 2542 (97.8%) |
| 2026-12-28 | filter-by-filter setting | 2542 (97.8%) |
| 2026-12-28 | filter and filters profiles | 2542 (97.8%) |
| 2026-12-28 | range profiles | 2542 (97.8%) |
| 2026-12-28 | deferred terms leaves | 2542 (97.8%) |
| 2026-12-28 | more aggregation profiles | 2542 (97.8%) |
| 2026-12-28 | diversified_sampler profiles | 2542 (97.8%) |
| 2026-12-28 | collected main query profiles | 2542 (97.8%) |
| 2026-12-28 | significant_text profiles | 2542 (97.8%) |
| 2026-12-28 | top_hits profiles | 2542 (97.8%) |
| 2026-12-28 | vectordb_columnar mode, vectors in columnar | 2545 (97.9%) |
| 2026-12-28 | field usage statistics | 2548 (98.0%) |
| 2026-12-28 | logsdb routing on sort fields | 2550 (98.1%) |
| 2026-12-28 | nested and sparse_vector in columnar | 2556 (98.3%) |
| 2026-12-28 | red indices (unassigned primaries) | 2560 (98.5%) |
| 2026-12-28 | data stream snapshots | 2561 (98.5%) |
| 2026-12-28 | auto_create_index setting, bit vectors in scripts | 2561 (98.5%) |
| 2026-12-28 | past time series backing indices | 2561 (98.5%) |
| 2026-12-28 | profiling of join queries | 2561 (98.5%) |
| 2026-12-28 | analysis files from the config directory | 2561 (98.5%) |
| 2026-12-28 | user agent regex files | 2561 (98.5%) |
| 2026-12-28 | elasticsearch.yml | 2561 (98.5%) |
| 2026-12-28 | completion with synonyms | 2561 (98.5%) |
| 2026-12-28 | node.processors | 2562 (98.5%) |
| 2026-12-28 | BigInteger in Painless | 2562 (98.5%) |
| 2026-12-28 | BigDecimal in Painless, source copied under filter_path | 2562 (98.5%) |
| 2026-12-28 | HTTP binding from network settings | 2562 (98.5%) |
| 2026-12-28 | registered_domain and hdr percentiles | 2564 (98.6%) |
| 2026-12-28 | plugins and mapper-size | 2564 (98.6%) |
| 2026-12-28 | mapper-murmur3 | 2564 (98.6%) |
| 2026-12-28 | index store types and store-smb | 2564 (98.6%) |
| 2026-12-28 | mapper-annotated-text | 2564 (98.6%) |
| 2026-12-28 | analysis-smartcn | 2564 (98.6%) |
| 2026-12-28 | analysis-nori | 2564 (98.6%) |
| 2026-12-28 | keystore and reload secure settings | 2565 (98.7%) |
| 2026-12-28 | transport port and TCP handshake | 2567 (98.7%) |
| 2026-12-28 | transport statistics, remote cluster connection | 2569 (98.8%) |
| 2026-12-28 | sniff-mode remote cluster connection | 2569 (98.8%) |
| 2026-12-28 | remote cluster connections, `_remote/info` | 2569 (98.8%) |
| 2026-12-28 | cross-cluster search, remote side | 2569 (98.8%) |
| 2026-12-28 | cross-cluster search coordinator | 2569 (98.8%) |
| 2026-12-28 | cross-cluster search statistics | 2569 (98.8%) |
| 2026-12-28 | master update queue, discovery stats | 2572 (98.9%) |
| 2026-12-29 | cluster state wire forms | 2572 (98.9%) |
| 2026-12-29 | whole cluster metadata on the wire | 2572 (98.9%) |
| 2026-12-29 | nodes join as followers | 2572 (98.9%) |
| 2026-12-29 | master actions for joined nodes | 2572 (98.9%) |
| 2026-12-29 | shard-level get, bulk and refresh for joined nodes | 2572 (98.9%) |
| 2026-12-29 | updates and search phases for joined nodes | 2572 (98.9%) |
| 2026-12-29 | sorted searches for joined nodes | 2572 (98.9%) |

## Milestones

From [MASTER_SPEC.md](MASTER_SPEC.md) §9, in dependency order:

| Milestone | Scope | Status |
|---|---|---|
| M0 Foundation | Lucene codec layer: read and write 10.x segments | Done for the formats Elasticsearch 9.6.0 writes by default; config parsing is partial |
| M1 Single node | REST layer, query DSL, aggregations, mappings, Painless | In progress |
| M2 Cluster | transport protocol, coordination, replication, recovery, snapshots | Not started |
| M3 Mixed cluster | join a live Java 9.6.0 cluster | Not started |
| M4 Platform features | security, ILM/SLM, CCR, async search, SQL | Not started |
| M5 ES\|QL | clean-room implementation | Not started |
| M6 Native mode | Tantivy-native codec, migration tooling | Not started |

## What works today

A single node with one copy of each shard (primaries only).

| Area | Status | Details |
|---|---|---|
| Lucene index format | Done for the default formats | postings, positions, stored fields, term vectors, doc values, norms, BKD points, bloom filter; flat, HNSW, scalar-quantized and binarized (bbq) vectors, with the HNSW graphs a flush builds for every vector format (float, byte, bit and bfloat16 vectors, the int8, int4 and bbq types, index-sorted segments) and a merge builds for every vector format, byte-identical to Elasticsearch's; the time series doc-values format (ES819, with its ZSTD-compressed binary blocks); doc-values skip indexes; the completion postings format (Completion104, with its suggester FSTs); ZSTD stored fields (`index.codec: best_compression`); merges; time_series indices (the ES95TSDB doc values, the index sort, and the synthetic `_id` with its ES94 bloom filter, also across merges); logsdb indices (ES812 postings, ES819 doc values, the `@timestamp` sort with its skip index); the ColumNAR doc-values format's string columns (written byte-identical to Elasticsearch's, read back and merged; the keyword fields of the columnar index modes). Flushed segments are byte-identical to Elasticsearch's (checked by [tools/diff_disk.py](tools/diff_disk.py)), and a live Elasticsearch serves searches from shards written by CellZorg; the segments of time-based indices are searched in Elasticsearch's order, newest `@timestamp` first |
| Shard engine | Done for one node | translog (request or async durability, flush and roll thresholds), refresh, flush, soft deletes, overwrite and delete, realtime get, force merge and natural merges |
| Cluster state on disk | Done for one node | reads and writes Elasticsearch's `_state` index; Elasticsearch and CellZorg can each start on the other's data path |
| Index APIs | Mostly done | create, delete, get, mappings (dynamic, also as runtime fields under `dynamic: runtime`, and put; the `_source` mapper's `enabled`, `includes` and `excludes`; the nested and array objects limits), field capabilities, settings updates, settings with their defaults (`include_defaults`; not x-pack's), close and open, blocks, aliases, rollover over aliases (its conditions, dry runs, the new index's name, the alias swap and `rollover_info`; not data streams), the resolve index and resolve cluster APIs, shrink, split and clone, allocation filters (`include`, `exclude`, `require`; an index they would keep off this node is refused), merge scheduler settings, component, composable and legacy templates (with a data stream lifecycle), simulate APIs, index statistics (`_stats`; no request or query cache yet, so their counters stay at zero), shard recoveries (`_recovery`), segments (`_segments`); the columnar and logsdb_columnar index modes' settings and mapping rules (flat objects with their per-prefix `dynamic` and `enabled` in `prefix_properties`, the `dynamic_strings` settings, the `multi_value`, `nullability` and `on_failure` field parameters) and their documents: keyword and text columns (a text field without terms answers its queries by analyzing its values again), ip fields in binary doc values, the columnar `_id` (by default, or as the `_id` mapping's mode in any index), the `multi_value` and `nullability` checks with `on_failure: ignore` keeping refused and malformed values in a failure column, keyword multi-fields, synthetic source and the `columnar_stored` source mode (each document's source rebuilt once, when indexed, and kept whole), queries, sorting, index sorting, aggregations, collapse and `docvalue_fields` over the columns; date math in index, alias and write target names (`<logs-{now/d}>`) |
| Document APIs | Done | index, create, get, delete, update, bulk, mget, get source, term vectors and multi term vectors, `_source` filtering, `force_synthetic_source` (get, mget and search), routing (also a required `_routing`, partitioned routing and `_routing` in doc values), optimistic concurrency; documents of time_series indices (routing from `routing_path`, `_tsid`, the synthetic `_id`), indexing pressure (the `indexing_pressure.memory.*` limits on in-flight writes and their rejections), indices without sequence numbers (`index.disable_sequence_numbers`: no optimistic concurrency or updates, `_seq_no` unsearchable) |
| Field types | Partial | text, keyword, long, integer, short, byte, double, float, half_float, date and date_nanos (with the root, en, fr and de locales), boolean, ip, binary, geo_point (with `null_value`; also under synthetic source, from its doc values; fetched by the `fields` option as GeoJSON, WKT or WKB), alias (field aliases, read as their fields by queries, aggregations, sorting, collapsing, fetching and field capabilities), dense_vector (float, byte, bit, bfloat16; dims set by the first document, float arrays of 128 to 4096 values mapped as vectors dynamically; under synthetic source, from the vector index or doc values), sparse_vector (features indexed as Lucene feature fields, term and terms queries scored by weight, stored values read back from term vectors for `_source` and synthetic source), rank_feature and rank_features (values indexed as Lucene feature fields, `positive_score_impact`, `null_value`), match_only_text (queryable through its doc values when it indexes no terms), scaled_float (`scaling_factor`, `coerce`, `ignore_malformed`, `null_value`; term, terms and range queries, sorting, aggregations, scripts, function_score, fetched fields, synthetic source; an object value under `ignore_malformed` is refused), token_count (`analyzer`, `null_value`, `enable_position_increments`; an integer to queries, sorting, aggregations and scripts; fetched from its doc values), flattened (its root and keyed queries, mapped sub-fields, synthetic source with `preserve_leaf_arrays`, sort and aggregations on the root and keys, passthrough, binary doc values in the columnar, logsdb and time_series modes), objects with `subobjects: false`, passthrough objects (their fields aliased at the root wherever a field is named: queries, aggregations, sorting, highlighting, suggesters and fetched fields), nested objects (the nested query, `dense_vector` fields inside them, nested fields in `fields`, synthetic source rebuilt from each nested document), integer_range, long_range, float_range, double_range, date_range and ip_range (range, term and terms queries with the intersects, within and contains relations, CIDR values, doc values, synthetic source, fetched fields; no aggregations yet), completion (indexing, weights, multi-fields including completion multi-fields, as a multi-field of another field, fetched fields, index stats, the completion suggester, category and geo context mappings). `copy_to` on every field type that takes it (index-time copies into the target's document, dynamic targets, synthetic source, fetched fields from every source path). Runtime fields in the mapping (boolean, date, double, geo_point, ip, keyword, long, composite, lookup): defined, validated, returned, merged and listed by field capabilities, but not evaluated yet, so a search over an index that has them is refused. Missing: others |
| Search | Partial | queries: match_all, match_none, term, terms, range (on keyword, text, boolean, date, ip and every numeric type, from terms, points or doc values; CIDR blocks on ip; term and terms on boolean), exists, ids, bool (with `minimum_should_match`; the whole query parsed before it is built, with Elasticsearch's nesting and clause limits and parse errors), prefix, wildcard, regexp, fuzzy, match (every option, fuzziness included), match_phrase (with slop; synonym, multi-phrase and token-graph queries when the search analyzer has synonyms, span queries over a multi-word synonym), match_phrase_prefix, match_bool_prefix, multi_match (every type, field patterns, cross_fields term blending), combined_fields (BM25F over the fields), terms lookups (the values of another document's field, fetched once per request), more_like_this (like and unlike texts, stored and artificial documents; Elasticsearch's term selection and scores), simple_query_string (Lucene's simple syntax over fields and patterns), query_string (Lucene's classic syntax: fields, groups, phrases, wildcards, regexps, fuzzy terms, ranges, boosts; UTC dates only), intervals (every rule and filter but the script filter), span queries (span_term, span_or, span_near with gaps, span_not, span_first, span_containing, span_within, span_multi, span_field_masking), knn (approximate over HNSW graphs, raw or quantized, with filtered ACORN walks, seeded passes and Elasticsearch's adaptive early termination, so the same neighbours are found and missed; on fields inside nested objects too, walking their graphs for each parent's best vector; query vectors also looked up from a document's field with the `lookup` builder; filtered on hnsw fields with Elasticsearch's post-filtered search, and on flat fields inside bool, dis_max, constant_score and function_score queries), function_score (weight, random_score, field_value_factor and the gauss, linear and exp decays on numeric and date fields, with function filters, every score and boost mode, max_boost and min_score, and script_score functions), script_score (Painless score scripts over the wrapped query's scores, with `min_score`), distance_feature (on date, date_nanos and geo_point fields, indexed or doc values only), rank_feature (linear, log, saturation and sigmoid functions over rank_feature fields and features of rank_features fields), geo_bounding_box and geo_distance (on geo_point fields), dense_vector (exact scoring with similarity overrides, raw or quantized vectors, unindexed fields), URI `q` (a query_string query), queries on the `_index` and `_index_mode` fields (term, terms, prefix, wildcard and match, the index name resolved as an index expression with aliases and wildcards). Runtime fields (the mapping's and `runtime_mappings`; keyword, long, double, date, ip and boolean, scripted or read from `_source`): term, terms, range, exists, match, prefix, wildcard and regexp queries as Elasticsearch's script field queries run them, and the `fields` option. Also multi-index and multi-shard search, total hits, `_source`, `fields`, the inner hits of nested queries (`_source`, `fields`, stored and doc-value fields, highlighting, nested levels, knn queries), the knn section (with its inner hits on nested fields; `rescore_vector` rescoring quantized and bbq vectors by their raw vectors), the deprecated kNN search API (`/{index}/_knn_search`, for requests compatible with version 8), field collapsing (`collapse` on keyword and numeric fields, its inner hits with sort, highlight and an inner collapse, `search_after`, the standard retriever's collapse), the `version` and `seq_no_primary_term` options, sort (field, score and doc sorts with `missing`, `mode`, `unmapped_type`, `track_scores`, `search_after`; `_geo_distance` sorts on geo_point fields; text fields with `fielddata: true` through the field data cache, its memory reported as Elasticsearch reports it), the can_match pre-filter that skips shards which cannot match, highlighting with the unified highlighter (sentence and word fragments as the JDK's root-locale break iterators cut them, whole values with `number_of_fragments: 0`, keyword fields, fields inside nested objects, every query the weight-matches mode serves, and the term extraction mode when weight matches are off: `require_field_match` false, the index setting, knn and nested queries; fields indexing offsets in their postings; stored fields read from the stored values, also with `_source` disabled), the plain highlighter (every fragmenter, fragments across values, `no_match_size`), the fvh highlighter (term vectors with offsets, `matched_fields`, every boundary scanner, phrase and tag options); `matched_fields` in the unified highlighter. The completion suggester (prefix, fuzzy and regex suggestions, `skip_duplicates`, category and geo contexts with boosts, precision and neighbours, across shards, the options' hits fetched like the search's). The term suggester (Lucene's spell checker with its string distances, suggest modes and frequency thresholds, merged across shards). The phrase suggester (the noisy-channel spell checker with direct candidate generators, the stupid backoff, Laplace and linear interpolation models over the field's shingles, confidence, `max_errors`, highlighting, merged across shards). `typed_keys` on search and multi-search. Scroll: point-in-time contexts per shard, `_search/scroll` rounds, clear_scroll, keep alives (`search.default_keep_alive`, `search.max_keep_alive`, `search.max_open_scroll_context`) and the scroll statistics; sliced scroll (`slice` by `_id` or by a numeric doc-values field). Multi-search (`_msearch`: header and body pairs, per-item errors). The indices options on search and count. Point in time (`_pit` open and close, searches and multi-search items over one, `_shard_doc` tiebreaks, slices by doc id ranges). `allow_partial_search_results=false` fails a search when some shards fail. The shard request cache (searches of size 0, counts and `request_cache=true`; its hits, misses and memory per shard; the clear cache API). Rescore: query rescorers over each shard's top window (`window_size`, `query_weight`, `rescore_query_weight`, `score_mode`), with collapse and named queries; script rescorers (Painless score scripts). Post filter: `post_filter` (the hits and their total filtered, the aggregations over every match). Explain: the explain API (`GET /{index}/_explain/{id}`) and `explain: true` hits (`_shard`, `_node`, `_explanation`) with Lucene's explanations of BM25 term and phrase weights, boolean, constant-score, dis_max, nested, script_score, function_score, span, intervals, combined_fields and rescored queries. The validate query API (`/_validate/query`, with `explain`, `rewrite` and `all_shards`): the Lucene query each shard would run, or why the query is invalid. Profiling (`profile: true`): per shard the query trees as Lucene weights them (Lucene and Elasticsearch class names and query texts, the per-leaf term queries of multi-term queries, rescore queries tagged with their rescorer), the collectors, the rescorers, the fetch phase with its sub-phases, the DFS phase and the request's source; the timings are this engine's own and aggregations are not profiled yet. The `dfs_query_then_fetch` search type: term and collection statistics gathered from every shard, summed, and used to score each one (knn searches always do this). `indices_boost` (index expressions, aliases and wildcards resolved to concrete indices, the first entry that reaches an index giving its boost). The `diversify` retriever: maximal marginal relevance over dense_vector embeddings, its inner retriever run in a point in time as Elasticsearch runs compound retrievers, the picks ranked in the outer search. The `rescorer` retriever: its inner retriever's hits rescored, then ranked in the outer search. Missing: sorting, aggregating and highlighting on runtime fields, composite and lookup runtime fields, other break-iterator locales, the phrase suggester's `collate` option, partial results when some shards fail |
| Aggregations | Partial | terms (ordered by key, count or a sub-aggregation path, single or compound; on keyword, ip, numeric, date and boolean fields and on text fields with `fielddata: true` or doc values), min, max, sum, avg, value_count, cardinality (HyperLogLog++, estimates identical to Elasticsearch's), percentiles, percentile_ranks and median_absolute_deviation (t-digest, values identical to Elasticsearch's; not the hdr method), stats, extended_stats, weighted_avg, geo_bounds and geo_centroid (on geo_point fields), histogram and date_histogram (fixed-offset time zones), geohash_grid and geotile_grid (with `bounds`), composite (terms, histogram, date_histogram and geotile_grid sources, paged by `after`), filter, filters, global and missing, range, date_range, ip_range, geo_distance and ip_prefix, nested and reverse_nested, `meta`, sub-aggregations under every bucket aggregation at any depth, and the pipeline aggregations avg_bucket, sum_bucket, max_bucket, min_bucket, stats_bucket, extended_stats_bucket, percentiles_bucket, derivative, cumulative_sum, serial_diff, bucket_sort, bucket_script, bucket_selector and moving_fn (not a pipeline `format`); terms aggregations build and cache global ordinals as Elasticsearch does (`eager_global_ordinals` builds them at refresh), with `shard_size`, `min_doc_count`, `shard_min_doc_count`, `show_term_doc_count_error`, `execution_hint`, `include`/`exclude` (patterns, values, partitions), `missing` and `value_type`; the metric aggregations take `missing` too (not on date_nanos or geo_point fields). Missing: the other types (425 of the aggregations module's 641 YAML tests pass) |
| Analysis | Partial | custom analyzers and normalizers from index settings (`index.analysis.*`) with the tokenizers standard, keyword, whitespace, letter, ngram and edge_ngram (with `token_chars`) and the token filters lowercase, uppercase, asciifolding, stop, trim, edge_ngram, ngram, reverse, porter_stem, keyword_marker and shingle (which turns graph queries off as in Elasticsearch); the built-in analyzers and the english analyzer; `index.max_ngram_diff` and `index.max_shingle_diff`; `default`, `default_search` and `default_search_quoted`; keyword normalizers (indexing, queries, `fields`, synthetic source); the `_analyze` API (also with `explain`); the synonym and synonym_graph filters with inline rules (Solr and WordNet formats) or rules from synonym sets; the synonyms management APIs (sets and rules in the `.synonyms` system index), with the reload of the search analyzers that use a set when it changes, and `_reload_search_analyzers`. Missing: char filters, the other filters and tokenizers, the other language analyzers, synonym filters that read synonym files |
| Cluster APIs | Partial | response filtering on every API (`filter_path`), `GET /`, cluster health, cluster state, the task list (listing, getting and cancelling tasks; each request runs as a task under its Elasticsearch action name), nodes info (with the thread pools), node statistics (indices at every level, OS, process, thread pools, file system, HTTP clients and routes, circuit breakers, script, ingest and indexing pressure counters, allocations; no JVM or transport figures), cluster info (`_info/{target}`), cluster statistics (`_cluster/stats`: shards, documents, store, segments, mapping, analysis and index version statistics, dense vector telemetry, search usage telemetry, the node figures this node can report), desired nodes, voting configuration exclusions (of absent nodes), cluster allocation explain (the server's allocation deciders over this node's routing; the disk watermarks are node settings), cluster reroute (the allocation commands, explained or refused by the same deciders), the desired balance (this node's routing as its own desired balance, the balance statistics and node weight; the computation counters modelled), the health report (the server's and the modules' indicators; x-pack indicators absent), cluster settings (the settings this node applies; others answer an explicit error), shard stores (`_shard_stores`), search shards (`_search_shards`), node removal prevalidation, feature state reset (the server's features). No transport, no second node (M2) |
| Cat APIs | Partial | the text tables and their options (`h`, `s`, `v`, `help`, `bytes`, `time`, `format`): aliases, count, health, templates, component templates, indices, shards, segments, master, node attributes, plugins, pending tasks, repositories, snapshots, recovery, allocation, field data, nodes (no JVM: the heap columns are zero), tasks, thread pools (Elasticsearch's pools and sizes; each request counted on the pool its action runs on), circuit breakers |
| Snapshots | Started | repositories: `path.repo` and the shared file system type; registering (with verification), listing, verifying, cleaning up and removing repositories, the cat, node statistics and health views of them; listing snapshots from the repository data and snapshot metadata Elasticsearch writes (`GET /_snapshot/{repository}/{snapshot}` with its sorting, paging and filters, and the cat view); creating snapshots in the same blob format, incrementally, with or without the global state (Elasticsearch restores them, and this node appends to repositories Elasticsearch wrote); deleting snapshots and cleaning up stale blobs, leaving the same blobs as Elasticsearch; restoring indices (renamed, with changed settings, over closed indices) from the snapshots either node writes; cloning snapshots within a repository and the snapshot status API; restoring the global state (persistent settings, templates and ingest pipelines); the default repository (`repositories.default_repository`). Missing: restoring feature states and the global state's other customs, snapshots of data streams, the other repository types |
| Scripting | Started | Painless score scripts (the `script_score` query and function): the language's syntax, types, casts, operators, control flow and local functions, run by an interpreter; `params`, `_score`, `doc` and the field API (`field(name)`, the `$` shortcut) over doc values of numeric, boolean and keyword fields; the script rescorer; script fields (`script_fields`); the vector functions (`cosineSimilarity`, `dotProduct`, `l1norm`, `l2norm`, `hamming`), `saturation`, `sigmoid` and the numeric decays; constant folding and the compiler's control-flow checks; arrays of primitives (`length`, indexing, for-each); the bucket_script, bucket_selector and moving-function contexts (with the MovingFunctions methods); runtime field scripts compiled in their contexts when a mapping is parsed and run in searches (`emit`, `params._source`, `on_script_error`, the values limits); compile and runtime errors as Elasticsearch reports them. Missing: runtime fields read by other scripts, the other script contexts (update, ingest, scripted metrics), stored scripts, dates in scripts |
| Ingest | Started | pipelines stored, listed and deleted (`/_ingest/pipeline`) with versions, dates, size and count limits and Elasticsearch's validation; pipelines run at index time (the `pipeline` parameter, `index.default_pipeline` and `index.final_pipeline`) with Elasticsearch's source rewriting, failures and statistics, and are snapshotted and restored; the ingest simulate API (`/_ingest/_simulate`), with pipeline substitutions and each document checked against its index's mapping or its templates'; no processors and no pipeline simulate API (`/_ingest/pipeline/_simulate`) yet |
| Not started | | security, ILM, ES\|QL, SQL |

Anything not implemented answers with an explicit error (`feature_not_supported`,
HTTP 400), never with a fake success. Known differences from Elasticsearch are
listed in [DIVERGENCES.md](DIVERGENCES.md).

## Next up

1. The rest of the columnar index modes: binary columns, phrases on
   text indexed without positions, the `_unmapped` sink.
2. Discovery statistics in the node statistics: the cluster state
   queue, published cluster states and cluster state update timings.
3. Runtime fields in sort, aggregations, highlighting and other
   scripts; composite and lookup runtime fields; dates in scripts.
4. Profiling aggregations; boolean clauses kept in the order Lucene's
   rewrites build them.
5. Ingest processors (`set`, `remove`, `rename` and the rest of
   ingest-common) and the pipeline simulate API.

## Repository layout

| Crate | What it is | Provenance |
|---|---|---|
| `core-codec-lucene` | Lucene 10 codecs, segment reader and writer, search runtime | Apache-2.0 port of Lucene |
| `core-analysis-lucene` | tokenizers and analyzers | Apache-2.0 port of Lucene |
| `es-codec` | Elasticsearch codecs and file formats (bloom filter, vectors, TSDB doc values, Smile, translog, state files) | AGPL port of Elasticsearch |
| `es-data` | mappings, document parsing, field values | AGPL port of Elasticsearch, plus original code |
| `es-index` | index service, shard engine, cluster state, templates | AGPL port of Elasticsearch |
| `es-rest` | REST layer and the `cz-node` binary | AGPL port of Elasticsearch |
| `painless` | the Painless scripting language: parser, semantic analysis, interpreter | AGPL port of Elasticsearch |
| `yaml-rest-runner` | runs the Elasticsearch YAML REST tests against a node and a reference | test infrastructure |

Documents: [MASTER_SPEC.md](MASTER_SPEC.md) (mission and milestones),
[ARCHITECTURE.md](ARCHITECTURE.md), [COMPATIBILITY.md](COMPATIBILITY.md),
[TESTING.md](TESTING.md), [AGENTS.md](AGENTS.md) (porting and provenance
rules), [FEATURE_MATRIX.yaml](FEATURE_MATRIX.yaml) (component registry).

## Building

```sh
cargo build --release --bin cz-node
cargo test
```

Run a node on a data directory:

```sh
target/release/cz-node 127.0.0.1:9200 --data ./data -Enode.name=node-1 -Ecluster.name=dev
```

The reference sources under `sources/` (Elasticsearch 9.6.0, OpenSearch and
its plugins) are pinned mirrors and are not part of this repository.

CellZorg is not affiliated with or endorsed by Elastic. "Elasticsearch" names
the product this project aims to be compatible with.
