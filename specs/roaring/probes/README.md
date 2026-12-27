# Probe records for specs/roaring

These records come from Elasticsearch 9.6.0 (build `652adcbb`), the ES2 reference
node at 127.0.0.1:9250, collected on 2026-12-27. All indices were `zz-rb-*`, with
1, 2 or 3 primary shards and 0 replicas, and were deleted afterwards. The
requests went through `scripts/es.py`, with JSON bodies and `Accept: application/json`.

| File | Contents | Cited as |
|---|---|---|
| `bitmap_terms-decoding.jsonl` | 192 `bitmap_terms` probes (rounds 1–4). Fields: `case`, `index`, `field` (`num` = integer, `big` = long), `value` (the exact base64 sent; values over 200 characters are cut to 120 characters, with the length noted), `status`, and either `hits` (with `values` = the matched field values in round 2) or `shard_failure_chain` = the `[type, reason]` pairs from `failed_shards[0].reason` downwards | `[P:dec#<case>]` |
| `verbatim-error-responses.json` | complete error bodies for representative cases | by case name |
| `agg-single-shard.jsonl` | `roaring_bitmap` on one shard (index `zz-rb-agg`). Each line has a set name (`i_*` = integer field `v`, `l_*` = long field `l`; the values are defined in `scripts/probe_agg.py`), the returned `value` (when under 300 characters), and a `decoded` summary: cookie, container count n, offsets present (`off`), then `key:kind c=… r=…` for each container | `[P:agg1#<set>]` |
| `agg-reduce.jsonl` | reduce probes on 2-shard (`agg2*`) and 3-shard (`agg3*`) indices. Each case has the per-shard results (`preference=_shards:N`), the reduced result, and in `agg3` the single-shard canonical encoding of the same set. The last line is the batched-reduce tally | `[P:red#<case>]` |
| `agg-empty-unmapped-terms.jsonl` | empty indices, unmapped fields, the `index_terms` path, mixed widths | `[P:empty#<case>]` |
| `scripts/` | the probe scripts. `rb.py` builds and parses raw Roaring bytes from the public format spec. `canon.py` is the canonical encoder of `format.md` §4, which matched all 39 single-shard sets byte for byte. `probe_extra.py` records the probes that were run inline | |

To reproduce, run from `scripts/` with `python -I <script> <phase>`. Each script
documents its phases. The index setup is in the `setup*` functions.
