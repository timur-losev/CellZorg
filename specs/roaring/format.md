# Roaring bitmap serialization: the 32-bit and 64-bit formats, and the bytes Elasticsearch writes

Method: **black-box and public spec**. The ES `bitmap` module
(`sources/elasticsearch-9.6.0/modules/bitmap`, triple-licensed, ported directly)
delegates encoding, decoding, OR and run-optimisation to the third-party library
RoaringBitmap 1.6.15 (Apache-2.0). That library's source is not in the mirror and
was not consulted. This spec describes the library's observable contract, as the
bitmap module exposes it. It was written from:

- **[FS]** the public Roaring format specification,
  <https://github.com/RoaringBitmap/RoaringFormatSpec> (README), cited by section;
- **[Y30]**, **[Y40]**: the module's YAML tests
  `src/yamlRestTest/resources/rest-api-spec/test/bitmap_terms/30_validation.yml`
  and `40_aggregation.yml`;
- **[M]**: the module's own Java sources, which show how each library call is used.
  They name the calls but contain no library code;
- **[P:…]**: probes against the 9.6.0 reference node (ES2). Raw records are in
  `probes/`, and the scripts that produced them are in `probes/scripts/`.
  `[P:dec#<case>]` refers to `probes/bitmap_terms-decoding.jsonl`, `[P:agg1#<set>]`
  to `probes/agg-single-shard.jsonl`, `[P:red#<case>]` to `probes/agg-reduce.jsonl`,
  and `[P:empty#<case>]` to `probes/agg-empty-unmapped-terms.jsonl`.

The error behaviours (which inputs are refused, and the verbatim ES responses) are
in `errors.md`. This file covers the formats, the reader's acceptance rules that
are not errors, and the canonical bytes ES writes.

Notation: `u16`, `u32`, `u64` and `i32`, `i64` are **little-endian** unsigned and
signed integers. "Key" means the high 16 bits of a 32-bit value. "Low" means its
low 16 bits. For a set of 16-bit lows, `c` is its cardinality and `r` its number
of maximal runs of consecutive values. For example, `{0,1,2,10,11,12,20}` has
c=7 and r=3.

---

## 1. Where the formats appear

| Place | Width | Format | Evidence |
|---|---|---|---|
| `bitmap_terms` query on an `integer` field: `value` | 32 | §2, base64 | [M] `IntBitmap.deserialize`, [Y30] |
| `bitmap_terms` query on a `long` field: `value` | 64 | §3 (portable), base64 | [M] `LongBitmap.deserializePortable`, [Y30] |
| `roaring_bitmap` aggregation on an `integer` field: `value` | 32 | §2, canonical per §4 | [Y40], [P:agg1] |
| `roaring_bitmap` aggregation on a `long` field: `value` | 64 | §3, canonical per §4 | [Y40], [P:agg1] |

In a JSON response, the aggregation `value` is the standard base64 (RFC 4648
alphabet, with `=` padding) of the bytes. For example, `{5, 10}` gives
`"OjAAAAEAAAAAAAEAEAAAAAUACgA="` [Y40]. A YAML comment in [Y40] says that in
binary XContent formats (CBOR, SMILE) the value is a raw byte string; this was
not probed. The base64 accepted on input is specified in `errors.md` §2.

---

## 2. The 32-bit format

### 2.1 Model [FS]
- A 32-bit value `v` is split into the key `v >>> 16` and the low part `v & 0xFFFF`.
- The values with the same key form one **container**. Containers are listed in
  strictly increasing key order. They are never empty, and each holds 1 to 65536
  values.
- There are three container kinds: **array**, **bitmap** (the spec calls it
  "bitset") and **run**.

### 2.2 Layout
The parts below follow one another with no padding.

1. **Cookie header**. There are two forms [FS cookie header]:
   - **No-run form**: `u32 cookie = 12346` (bytes `3a 30 00 00`), then
     `u32 n` = the number of containers. This form cannot mark run containers.
     It is the only form that can express an empty bitmap (n = 0).
   - **Run form**: `u32 word` whose low 16 bits are `12347` (bytes `3b 30`) and
     whose high 16 bits are `n − 1`. It is followed by a **run-flag bitset** of
     `(n + 7) / 8` bytes: bit `i % 8` of byte `i / 8` is 1 if container `i` is
     a run container. n is therefore 1 to 65536.
2. **Descriptive header**: n pairs `(u16 key, u16 cardinality − 1)`, in container
   order [FS descriptive header].
3. **Offset header**: n × `u32`, the byte offset of each container's body,
   counted from the first byte of the cookie. It is **present if and only if** the
   cookie is 12346, or the cookie is 12347 and n ≥ 4 [FS offset header]. In the
   64-bit format the offsets are counted from the start of the bucket's own 32-bit
   bitmap, not from the start of the whole stream
   ([P:agg1#l_bucket_many_containers] is byte-identical to an encoder that does this).
4. **Container bodies**, in container order [FS container storage]:
   - **array**: c × `u16` low values, strictly increasing. Size 2c.
   - **bitmap**: exactly 8192 bytes, 1024 × `u64` words. Value `j` is bit
     `j % 64` of word `j / 64`. Size 8192.
   - **run**: `u16 nruns`, then nruns × (`u16 start`, `u16 length − 1`).
     The run `(s, l)` stands for the values `s … s + l`. Size `2 + 4·nruns`.

How a reader tells the kinds apart [FS descriptive header]:
- the run flag is set → run;
- otherwise, cardinality ≤ 4096 → array;
- otherwise (cardinality > 4096) → bitmap.

So a container with more than 4096 values that is not marked as a run is always
read as an 8192-byte bitmap. "An array of more than 4096 values" cannot be
expressed. A body written as a 2c-byte array with c > 4096 is read as a bitmap,
and then fails validation (`errors.md` §4, [P:dec#array-shaped body, declared card 5000 (10000 bytes)]).

### 2.3 What the ES reader accepts that is not canonical
These inputs are accepted by `bitmap_terms` on an integer field. In the probes
they returned hits, not errors:

| Input | Result | Evidence |
|---|---|---|
| Base64 with the `=` padding left off | accepted | [P:dec#missing padding] |
| Trailing bytes after a complete 32-bit bitmap | accepted and ignored | [P:dec#trailing bytes after valid (12346)], [P:dec#trailing bytes after valid (12347)], [P:dec#cookie 12346 count 0 + trailing] |
| Offset-header values that are wrong (0, 0xFFFFFFFF) | ignored; bodies are read in sequence | [P:dec#bogus offsets (12346)], [P:dec#bogus offsets (12346, 0xFFFFFFFF)], [P:dec#bogus offsets (12347, 4 containers)] |
| Cookie 12347 with no run flag set | accepted | [P:dec#cookie 12347 n=1 no run flag (array {5,10})] |
| Run-flag bits set beyond container n | ignored | [P:dec#cookie 12347 extra flag bits beyond n] |
| Empty bitmap (`12346`, n = 0) | accepted, matches nothing | [P:dec#cookie 12346 count 0 (empty)] |
| An array container whose values form runs (e.g. 0..4095) | accepted | [P:dec#array consecutive 0..4095 (non-canonical)] |
| A bitmap container that would be smaller as a run (0..4999) | accepted | [P:dec#bitmap declared 5000, actual 5000 (valid)] |
| A run container's header cardinality different from the sum of its runs | accepted; the header value is ignored, and the runs define the values | [P:dec#run card mismatch (declared 5, actual 10)], [P:dec#run card mismatch (declared 20, actual 10)], [P:dec#run c3 r1 declared card 1] |
| A run whose end `start + length − 1` passes 65535 | accepted. When matching, only the values ≤ 65535 of that container are used: `(65530, 10)` in key 0 matched 65530…65535 and not 65536…65540 | [P:dec#wrap run (65530,10)], [P:dec#wrap run key1 (65530,10)], [P:dec#wrap run (65535,1)], [P:dec#run (65535,65535) wrap full] |
| 65536 containers (the maximum) | accepted | [P:dec#65536 containers (key 0xFFFF present)] (it reached the negative-value check, which runs after validation) |

The structural rules that **are** enforced are in `errors.md` §4.

### 2.4 Worked examples (verified byte for byte against ES output)
- `{5, 10}`: `3a 30 00 00 | 01 00 00 00 | 00 00 01 00 | 10 00 00 00 | 05 00 0a 00`
  = `OjAAAAEAAAAAAAEAEAAAAAUACgA=` [Y40].
- `{0,1,2,3}`, one run container, cookie 12347, n = 1 < 4 so no offsets:
  `3b 30 00 00 | 01 | 00 00 03 00 | 01 00 00 00 03 00` = `OzAAAAEAAAMAAQAAAAMA` [P:agg1#i_c4_r1].
- `{5, 10, 1000} ∪ {131072 … 131171}` (the [FS] worked example), as ES writes it:
  `3b 30 01 00 | 02 | 00 00 02 00 | 02 00 63 00 | 05 00 0a 00 e8 03 | 01 00 00 00 63 00`
  = `OzABAAIAAAIAAgBjAAUACgDoAwEAAABjAA==` (the canonical encoder of §4, which is byte-exact on all 39 probe sets).
- Four run containers, keys 0 to 3, each `{0…9}`: cookie word `3b 30 03 00`, flag byte `0f`,
  4 header pairs, then offsets `25 00 00 00, 2b 00 00 00, 31 00 00 00, 37 00 00 00`
  (37 = 4 + 1 + 16 + 16), then bodies `01 00 00 00 09 00` × 4 [P:agg1#i_four_run_containers].
- Empty: `3a 30 00 00 00 00 00 00` = `OjAAAAAAAAA=` [P:agg1#nomatch].

---

## 3. The 64-bit "portable" format

### 3.1 Layout [FS extension for 64-bit implementations], [M] `LongBitmap`
1. `u64 bucket count`. The spec allows `0 … 2^32 − 1`, with the high 32 bits zero.
2. For each bucket, in ascending unsigned order of its key: `u32 high` (the high
   32 bits of the values), then a complete 32-bit bitmap (§2) holding the low 32
   bits.

A value is `(high << 32) | low32`. The 32-bit bitmap inside a bucket has its own
cookie, header and offsets. Its offsets are counted from that bitmap's first
byte (§2.2).

Example, `{1, 2^40, 2^63 − 1}` [Y40]:
`03 00 00 00 00 00 00 00` · `00 00 00 00` + 32-bit `{1}` · `00 01 00 00` + 32-bit `{0}` ·
`ff ff ff 7f` + 32-bit `{0xFFFFFFFF}` (key 0xFFFF, low 0xFFFF)
= `AwAAAAAAAAAAAAAAOjAAAAEAAAAAAAAAEAAAAAEAAAEAADowAAABAAAAAAAAABAAAAAAAP///386MAAAAQAAAP//AAAQAAAA//8=`.

Empty: `00 × 8` = `AAAAAAAAAAA=` [P:agg1#nomatch].

### 3.2 What the ES reader accepts (64-bit, `bitmap_terms` on a long field)
| Input | Result | Evidence |
|---|---|---|
| Bucket count read as **`i64`**: a negative count (bit 63 set, e.g. `ff × 8`, `2^63`, `0xFFFFFFFF00000000`) | treated as zero buckets. With nothing after it the bitmap is empty (0 hits). With bytes after it, the trailing-bytes error | [P:dec#count -1], [P:dec#count 2^63], [P:dec#64 count -2^32 (0xFFFFFFFF00000000)], [P:dec#64 count -1 + bucket bytes] |
| A count larger than the buckets present (2^31, 2^32, 2^32 + 1, 2, 1 + 2^40) | bucket reading runs out of bytes: EOF error (no separate size check) | [P:dec#count 2^32], [P:dec#count 2^31], [P:dec#count 2, 1 bucket present] |
| Bucket keys out of order | accepted; the buckets are re-sorted by key (unsigned) | [P:dec#high keys unsorted (1 then 0)], [P:dec#64 unsorted keys values] (matched 5 and 2^32 + 1) |
| A key repeated | accepted; **the later bucket replaces the earlier one**, even when the later one is empty | [P:dec#64 dup keys (1:{1}),(1:{7})] → only 2^32 + 7; [P:dec#64 dup keys (1:{7}),(1:{1})] → only 2^32 + 1; [P:dec#64 dup keys (1:{1}),(1:empty)] → nothing |
| An empty bucket (inner bitmap `12346`, n = 0) | accepted and ignored, alone or among others | [P:dec#empty bucket only], [P:dec#empty bucket among others] |
| An empty bucket with a key ≥ 0x80000000 | ignored; it does not trigger the negative-value refusal | [P:dec#64 neg key with empty bitmap + bucket0] |
| Trailing bytes after the last bucket | **refused** (`errors.md` §5) | [Y30], [P:dec#trailing bytes] |
| Inner 32-bit bitmaps that break the §2 structural rules | **accepted without validation**; see `errors.md` §6 for what then matches | [M] (no validation call on the long path), [P:dec#inner array unsorted] etc. |
| Inner bitmap with wrong offsets | ignored, as in §2.3 | [P:dec#64 inner 12346 bogus offsets] |
| Values whose low 32 bits are ≥ 2^31 (e.g. 2^31 in bucket 0) | ordinary positive longs; accepted | [P:dec#low key values with sign bit in bucket 0 (2^31)] |

---

## 4. Canonical serialisation (the `roaring_bitmap` aggregation)

The aggregation collects the distinct values, run-optimises, and serialises
([M] `RoaringBitmapAggregator.buildAggregation`: `optimize()` then
`serialize()`; the 32-bit side uses the no-portable-flag serialisation and the
64-bit side uses `serializePortable`). The bytes below were checked
**byte for byte** against ES for 39 value sets (29 integer, 10 long). The
encoder used for the check is `probes/scripts/canon.py`, and every set matched.

### 4.1 Container kind for one key (one shard)
For the lows of one key, with cardinality `c` and run count `r`:

```
non_run_size = 2·c        if c ≤ 4096   (array)
             = 8192       if c > 4096   (bitmap)
kind = run                       if 2 + 4·r  <  non_run_size      (strictly smaller)
     = array                     else if c ≤ 4096
     = bitmap                    else
```

A tie between run and array (`2 + 4r == 2c`, i.e. `c = 2r + 1`) stays **array**.
A tie with the bitmap is impossible, because `2 + 4r` never equals 8192. The run
limit is therefore r ≤ 2047 when c > 4096.

Evidence, from [P:agg1]:

| Set | c | r | Sizes (run vs non-run) | Written as |
|---|---|---|---|---|
| `i_arr2_r1` {0,1} | 2 | 1 | 6 vs 4 | array |
| `i_tie_c3_r1` {0,1,2} | 3 | 1 | 6 = 6 | **array** |
| `i_c4_r1` {0..3} | 4 | 1 | 6 vs 8 | run |
| `i_tie_c7_r3` | 7 | 3 | 14 = 14 | **array** |
| `i_c8_r3` | 8 | 3 | 14 vs 16 | run |
| `i_c6_r3` | 6 | 3 | 14 vs 12 | array |
| `i_tie_c4095_r2047` | 4095 | 2047 | 8190 = 8190 | **array** |
| `i_c4096_r2047` | 4096 | 2047 | 8190 vs 8192 | run |
| `i_c4096_r2048` | 4096 | 2048 | 8194 vs 8192 | array |
| `i_arr4096_sparse` | 4096 | 4096 | 16386 vs 8192 | array |
| `i_arr4096_consec` 0..4095 | 4096 | 1 | 6 vs 8192 | run |
| `i_bm4097_sparse` | 4097 | 4097 | vs 8192 | bitmap |
| `i_bm_r2047` | 6141 | 2047 | 8190 vs 8192 | run |
| `i_bm_r2048` | 6144 | 2048 | 8194 vs 8192 | bitmap |
| `i_bm_r1` 0..4999 | 5000 | 1 | 6 vs 8192 | run |
| `i_full` 0..65535 | 65536 | 1 | run `(0, 65535)`, header card−1 = 0xFFFF | run |
| `i_full_minus_mid` | 65535 | 2 | | run |
| `l_tie_c3_r1`, `l_c4_r1`, `l_bm_r2047`, `l_bm_r2048` | | | same rule inside 64-bit buckets | as for 32-bit |

A run body lists the maximal runs in ascending order. Each run is written as
`(start, length − 1)`, and the header records the true `c − 1`.

### 4.2 Cookie, flags, offsets
- Cookie **12347** if at least one container is a run, otherwise **12346**
  ([P:agg1]: every set with a run container uses 12347; all others use 12346).
- Run-flag bytes: `(n + 7) / 8`, with the unused high bits zero
  ([P:agg1#i_mixed_run_array]: n = 5, flags `05`).
- Offsets: written iff cookie 12346 or n ≥ 4 ([P:agg1#i_three_run_containers]
  has none, [P:agg1#i_four_run_containers] and [P:agg1#i_mixed_run_array] have them),
  with the values of §2.2.
- Empty set: `12346`, n = 0 (8 bytes).

### 4.3 64-bit (long field)
- `u64` count = the number of distinct high halves. Buckets are written in
  ascending order of the high half, and none is empty. Each bucket's 32-bit
  bitmap is canonical by §4.1 and §4.2, on its own ([P:agg1#l_buckets],
  [P:agg1#l_cross_bucket_run]: values 2^32−10 … 2^32+9 give two buckets, each with
  one run container).
- Empty set: 8 zero bytes.

### 4.4 Empty and unmapped results
| Situation | `value` | Evidence |
|---|---|---|
| Mapped integer field, no matching documents, or index with no documents, or documents without the field | `"OjAAAAAAAAA="` | [P:agg1#nomatch], [P:empty#zz-rb-nodocs field v], [P:empty#zz-rb-novals field v] |
| Mapped long field, same situations | `"AAAAAAAAAAA="` | same, field `l` |
| Field unmapped in every searched index | `null` | [P:empty#zz-rb-nodocs field nosuch], [P:empty#unmapped everywhere, 2 indices] |
| Field mapped in some indices and unmapped in others | the unmapped results are skipped in the reduce | [M] `InternalRoaringBitmap` reducer; [P:empty#it + nodocs (2 results, one empty)] |
| Field `integer` in one index and `long` in another | error (`errors.md` §7) | [P:empty#integer index + long index] |

The `index_terms: true` fast path (match_all, no deletions) gives the same bytes
as the doc-values path: [P:empty#index_terms match_all 7 segments …] equals
[P:agg1#i_tie_c7_r3].

### 4.5 Multi-shard reduce: when the result is not the §4.1 encoding
- **One shard result** (a one-shard index, or `preference=_shards:N`): the
  shard's bytes are returned **unchanged** ([M] `mustReduceOnSingleInternalAgg`
  returns false). They are canonical by §4.1.
- **Two or more shard results**: the coordinating node decodes each result,
  ORs them together in turn, run-optimises once more, and serialises ([M]
  reducer). The value set is the union. For every container the encoding
  equals §4.1, **except** in the run/array tie (`c ≤ 4095`, `c = 2r + 1`). For a
  tie the result depends on how the fold went:

  **Fold model** (it explains every reduce probe). Process the shard results in
  ascending shard order (for one index: shard number). Give each container a
  *tag*, which is its kind:
  1. Start from the first result. Each container's tag is the kind it was
     serialised with.
  2. For each further result and each key:
     - key present on one side only → it keeps that side's tag;
     - key present on both sides, **and one tag is run** → recompute `c, r` for
       the union. Tag = run if `2 + 4r ≤ non_run_size` (**a tie goes to run**),
       else array if c ≤ 4096, else bitmap;
     - key present on both sides, neither tag run → tag = array if c ≤ 4096,
       else bitmap.
  3. At the end, a container tagged run is written as run (it always satisfies
     `≤`). Any other container is written by §4.1, where a tie goes to array.

  Evidence [P:red]:
  - Tie, a run among the inputs, the run seen last or with no array/array step after it → **run**:
    `t1_run_then_arr_tie`, `t1_arr_then_run_tie`, `rr_tie`, `rr_union_tie`, `run_bigarr_tie`
    (c=4095, r=2047), `run_arr_tie_s97`, `arr_arr_run_tie`, `run_arr_arr_tie`,
    `run_then_empty_then_arr_tie`, `run_covered_by_union_tie_pairs`, `mid_arr_S_F_run`,
    `l_t1_run_then_arr_tie` (64-bit bucket). The single-shard encoding of each of these
    sets is array (column `single_shard_canonical`).
  - Tie, a run input, but an intermediate run∪array union that was strictly
    smaller as an array, then array-only steps → **array**: `mid_arr_run_S_F`,
    `mid_arr_S_run_F` (union step 1: c=202, r=103, run 414 > array 404).
  - Tie, arrays only → **array**: `t3_tie_c7_split`, `t8_run_or_run_tie_c4095`
    (both shards array), `arr3_tie`, `t6_same_tie_both`.
  - Not a tie: §4.1 holds whatever the inputs: `t5_run_arr_bigger` (run∪array,
    410 > 402 → array), `rr_union_array_smaller` (run∪run → array),
    `t4_runs_to_2048` and `t4b_runs_to_2048_rr` (2048 runs, c > 4096 → bitmap),
    `t9_bitmap_or_run_full` (bitmap∪bitmap = 0..65535 → run), `t10_arrays_to_bitmap`
    (c=4096 → array), `t11_arrays_to_bitmap4097` (c=4097 → bitmap), `t7_run_plus_run_merge`.
  - Empty shard results (no matches) add no containers: `t2_tie_c3_vs_empty`.
  - 64-bit: buckets are merged by high key, and each bucket's containers follow
    the same model (`l_t1_run_then_arr_tie`, `l_t2_buckets`).
- **Batched (partial) reduce.** When `batched_reduce_size` is less than the
  number of shards, partial reduces run as results arrive. Each partial reduce
  run-optimises and serialises its result. That result is then an input to the
  next step, with the tags it was serialised with. The order then depends on
  arrival, and **ES is not deterministic** for ties: shards `[0,1,2] | [3] | [10]`
  (union c=5, r=2, a tie) gave array 15/15 times with the default batch size, but
  array 11/15 and **run 4/15** with `batched_reduce_size=2`
  ([P:red#batched]). See OPEN-3.

---

## 5. Value semantics

- **Unsigned order.** Keys, lows, bucket keys and values are ordered as unsigned
  integers [FS unsigned integers in Java], [FS 64-bit extension].
- **32-bit sign bit.** An `integer` value `v < 0` is the u32 `v + 2^32`. It lies
  in a container whose key is ≥ 0x8000 and sorts after every non-negative value.
  For example, `-1` is key 0xFFFF with low 0xFFFF:
  `{5, -1}` = `OjAAAAIAAAAAAAAA//8AABgAAAAaAAAABQD//w==` [Y30], and
  `{−2^31}` = key 0x8000 with low 0: `OjAAAAEAAAAAgAAAEAAAAAAA` [Y30].
- **Refusals in `bitmap_terms`** (`errors.md` §3.5, §5.3). An integer-field bitmap
  is refused if its largest value (unsigned) has bit 31 set, i.e. any container
  key ≥ 0x8000. A long-field bitmap is refused if any **non-empty** bucket has a
  high key ≥ 0x80000000 [Y30], [P:dec#negative {5, 2^31}], [P:dec#negative {-1}],
  [P:dec#high key 0x80000000 (negative)], [P:dec#high key 0xFFFFFFFF + 0].
  Values 0…2^31−1 and 0…2^63−1 are accepted ([P:dec#max int {2^31-1}]).
- **The aggregation** never writes such values. It refuses any negative field
  value with an error (`errors.md` §7). So integer results only have keys
  0…0x7FFF, and long results only have bucket keys 0…0x7FFFFFFF ([Y40]: Long.MAX_VALUE
  is bucket `ff ff ff 7f`, key 0xFFFF, low 0xFFFF).

---

## 6. OPEN items

- **OPEN-1** (64-bit, unvalidated inner bitmaps). The values that match when an
  inner bitmap is malformed come from the query's merge over a malformed
  iterator. They are recorded in `errors.md` §6 but not explained by a rule.
- **OPEN-2** (32-bit run past 65535). Matching keeps only the values ≤ 65535
  (§2.3). Whether such a run has other visible effects (cost estimates, the
  range-cover shortcut of the BKD query) was not probed.
- **OPEN-3** (batched reduce). With `batched_reduce_size` below the shard count,
  ES itself is not deterministic for run/array ties (§4.5). Any outcome the fold
  model allows for some arrival order is ES-conformant. Which one we choose is an
  implementation decision.
- **OPEN-4** (multi-index fold order). "Ascending shard order" was established
  for the shards of one index. With several indices, the order across indices is
  assumed to be the search's shard order (index name, then shard number). This was
  not probed.
- **OPEN-5** (binary XContent). The raw-bytes representation of `value` in
  CBOR/SMILE responses was not probed ([Y40] comment only).
