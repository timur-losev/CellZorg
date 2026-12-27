# Roaring bitmap decoding and aggregation errors, as Elasticsearch 9.6.0 reports them

Method: **black-box**, plus the ES module sources for the ES-side messages. The
sources and the evidence notation are as in `format.md`. `[P:dec#<case>]` is a
line of `probes/bitmap_terms-decoding.jsonl` (192 probes: rounds 1–4). Each line
gives the request `value`, the HTTP status, and either the hit count or the
shard-failure `caused_by` chain as `[type, reason]` pairs.
`probes/verbatim-error-responses.json` holds complete response bodies.

Probe setup: `zz-rb-err` (1 shard, `num: integer`, `big: long`, with ints
0,1,2,5,10,11,12,15,20,65535,65536,65537,131072,2^31−1 and longs
0,1,5,10,2^32,2^32+1,2^32+2,2^33+1,2^40,2^63−1). `zz-rb-wrap` (1 shard, docs
`{num, big}` = 0…20, 65520…65551, 131065…131079, plus `big` = 2^32…2^32+11).

---

## 1. Order of the checks in `bitmap_terms`, and the response envelope

The query is built on each shard ([M] `BitmapTermsQueryBuilder.doToQuery`):
1. The field must be a mapped `integer` or `long` indexed with points or terms.
   Otherwise: `[bitmap_terms] query is not supported on field [<f>]: only supported on [integer] and [long] fields indexed with points or terms`
   ([M]; outside this spec).
2. **Base64 decode** (§2). On failure the wrapper reason is
   `[bitmap_terms] query expects a base64-encoded RoaringBitmap value`.
3. **Read** the bytes (32-bit: §3, 64-bit: §5).
4. **Validate** (32-bit only, §4).
5. Refuse **negative values** (§3.5, §5.3).

Steps 3 and 4 share one wrapper reason:
- integer field: `[bitmap_terms] query value is not a valid serialized RoaringBitmap`
- long field: `[bitmap_terms] query value is not a valid serialized 64-bit RoaringBitmap in the portable format`

**Envelope** (verbatim, [P:dec#keys unsorted]; `probes/verbatim-error-responses.json`).
HTTP 400. Ids vary:

```json
{"error":{"root_cause":[{"type":"query_shard_exception",
   "reason":"failed to create query: [bitmap_terms] query value is not a valid serialized RoaringBitmap",
   "index_uuid":"NMcIqeNmSVGm7uk-P_ddcQ","index":"zz-rb-err"}],
 "type":"search_phase_execution_exception","reason":"all shards failed","phase":"query","grouped":true,
 "failed_shards":[{"shard":0,"index":"zz-rb-err","node":"yXmi4HLgQ0qpqCT0bZXuYg",
   "reason":{"type":"query_shard_exception",
     "reason":"failed to create query: [bitmap_terms] query value is not a valid serialized RoaringBitmap",
     "index_uuid":"NMcIqeNmSVGm7uk-P_ddcQ","index":"zz-rb-err",
     "caused_by":{"type":"illegal_argument_exception",
       "reason":"[bitmap_terms] query value is not a valid serialized RoaringBitmap",
       "caused_by":{"type":"illegal_argument_exception",
         "reason":"the bitmap's internal structure is not valid"}}}}]},
 "status":400}
```

Shape of the chain under `failed_shards[i].reason`, which is what the tables
below give:

| Stage | Chain |
|---|---|
| base64, read, validate | `query_shard_exception` "failed to create query: W" → `illegal_argument_exception` W → **cause** |
| negative values | `query_shard_exception` "failed to create query: N" → `illegal_argument_exception` N (no further cause) |

`root_cause` has only the `query_shard_exception` (with `index_uuid`, `index`).
There is no top-level `caused_by`. Below, "**cause** = `t` / `r`" means the last
link has type `t` and reason `r`. `null` means a JSON `null` reason.

---

## 2. Base64 stage (both widths)

The decoder is RFC 4648 basic: the alphabet is `A–Z a–z 0–9 + /`, with no line
breaks and no URL-safe alphabet. Behaviour, established by the probes:

0. The string becomes bytes one UTF-16 unit at a time. A unit ≤ U+00FF becomes
   that byte. Any other unit becomes `0x3F` (`?`) ([P:dec#b64 euro sign] → `3f`).
1. Length 0 → empty byte array, with no base64 error. The read stage then fails
   ([P:dec#empty string]).
2. Length 1 → cause `illegal_argument_exception` /
   `Input byte[] should at least have 2 bytes for base64 bytes`, whatever the
   character ([P:dec#b64 single char A], [P:dec#b64 ! (length 1)]).
3. Scan left to right, counting k = the characters in the current 4-character
   unit:
   - an alphabet character: k += 1. At k = 4, emit 3 bytes and set k = 0;
   - `=` with k = 0 → `Input byte array has wrong 4-byte ending unit`
     ([P:dec#b64 only padding ==], [P:dec#b64 AAAA=], [P:dec#padding in the middle]);
   - `=` with k = 1 → stop scanning (step 4 reports it);
   - `=` with k = 2 → the next character must be `=`. Both are consumed and
     scanning stops. Otherwise (another character, or the end) →
     `Input byte array has wrong 4-byte ending unit`
     ([P:dec#b64 AA=], [P:dec#b64 AA=B], [P:dec#b64 one = of two needed]);
   - `=` with k = 3 → consumed; stop scanning;
   - any other byte `b` → `Illegal base64 character X`. X is `b` as a **signed**
     byte in lowercase hex without leading zeros: 0x20 → `20`, LF → `a`,
     `!` → `21`, `-` → `2d`, `_` → `5f`, 0xE9 → `-17`
     ([P:dec#not base64], [P:dec#embedded newline], [P:dec#b64 A! ],
     [P:dec#b64 minus sign], [P:dec#url-safe alphabet], [P:dec#b64 latin-1 char e9]).
4. After the scan stops: if k = 1 → `Last unit does not have enough valid bits`
   ([P:dec#b64 5 chars (len%4==1)], [P:dec#b64 4 chars A===], [P:dec#b64 A=]). If k = 2,
   emit 1 byte. If k = 3, emit 2 bytes. Unused low bits may be non-zero
   ([P:dec#b64 non-zero pad bits (B before =)] accepted). Missing padding is
   accepted ([P:dec#missing padding]).
5. Characters left after the stop point →
   `Input byte array has incorrect ending byte at P`, where P is the 0-based index
   of the first one. This check comes after step 4, and those characters are not
   checked against the alphabet
   ([P:dec#extra padding] → `at 28`, [P:dec#b64 V with trailing space] → `at 28`,
   [P:dec#b64 AAA=A], [P:dec#b64 AA==A], [P:dec#b64 illegal after padding AA==!] → `at 4`).

All of these have the chain `query_shard_exception` "failed to create query:
[bitmap_terms] query expects a base64-encoded RoaringBitmap value" →
`illegal_argument_exception` (same reason) → cause. The same holds for long fields
([P:dec#not base64] on `big`).

---

## 3. 32-bit read stage (integer field)

The reader works through the bytes in order. Let L be the byte count. The first
failure wins:

| # | Condition | Cause (type / reason) | Evidence |
|---|---|---|---|
| R1 | fewer than 4 bytes for the cookie | `buffer_underflow_exception` / `null` | [P:dec#empty string], [P:dec#1 byte], [P:dec#2 bytes of cookie], [P:dec#b64 AAA] |
| R2a | cookie low 16 bits = 12347 → n = high 16 bits + 1; fewer than `(n+7)/8` flag bytes | `buffer_underflow_exception` / `null` | [P:dec#cookie 12347 only (n=1, no flags)] |
| R2b | cookie = 12346 exactly; fewer than 4 bytes for n | `buffer_underflow_exception` / `null` | [P:dec#cookie 12346 only], [P:dec#cookie 12346 + 3 count bytes] |
| R2c | cookie 12346, n (read as `i32`) > 65536 | `i_o_exception` / `org.roaringbitmap.InvalidRoaringFormat: Size too large` | [P:dec#cookie 12346 count 65537], [P:dec#cookie 12346 count 2^31-1] |
| R2d | cookie 12346, n < 0 as `i32` | `negative_array_size_exception` / n in decimal, e.g. `-1`, `-65536`, `-2147483648` | [P:dec#cookie 12346 count 0xFFFFFFFF], [P:dec#12346 count 0xFFFF0000], [P:dec#12346 count 0x80000000] |
| R2e | any other cookie (including 12346 with non-zero high bits) | `i_o_exception` / `org.roaringbitmap.InvalidRoaringFormat: I failed to find one of the right cookies. C`, C = the whole u32 cookie as a **signed** decimal `i32` | [P:dec#cookie zero] (`0`), [P:dec#cookie 12345], [P:dec#cookie 12346 with high16=1] (`77882`), [P:dec#cookie 0xFFFF303A] (`-53190`), [P:dec#cookie 0x8000303A] (`-2147471302`) |
| R3 | fewer than 4n bytes for the descriptive header | `buffer_underflow_exception` / `null` | [P:dec#cookie 12346 count 1, no header], [P:dec#cookie 12346 count 65536 (truncated)], [P:dec#cookie 12347 n=65536 truncated], [P:dec#cookie 12347 n=1 flags, no header] |
| R4 | offsets present (cookie 12346, or 12347 with n ≥ 4) and `pos + 4n > L`, where pos is the position after the descriptive header | `illegal_argument_exception` / `newPosition > limit: (A > L)`, A = pos + 4n | [P:dec#cookie 12346 count 1, header, no offsets] `(16 > 12)`, [P:dec#12346 count 2 header, 1 offset] `(24 > 20)`, [P:dec#12346 count 65536 header only] `(524296 > 262152)`, [P:dec#12347 n=4 header, no offsets] `(37 > 21)`, [P:dec#12347 n=4 header, 2 offsets] `(37 > 29)` |
| R5 | a container body is short (array 2c, bitmap 8192, run 2 + 4·nruns) | `buffer_underflow_exception` / `null` | [P:dec#cookie 12346 count 1, header+offset, no body], [P:dec#cookie 12346 array card 2, 1 value present], [P:dec#bitmap truncated], [P:dec#cookie 12347 run container truncated runs], [P:dec#cookie 12347 run count only], [P:dec#12346 count 2 header, offsets, no bodies], [P:dec#12347 n=3 header, no bodies] |

Notes:
- The order is: cookie → flags or n → the size checks R2c and R2d (before the
  header is read: [P:dec#cookie 12346 count 0xFFFFFFFF] has no header bytes and
  still reports R2d) → header → offsets (skipped, never read) → bodies.
- Offsets are skipped, not checked (`format.md` §2.3).
- Bytes after the last body are ignored, so trailing bytes are accepted
  ([P:dec#trailing bytes after valid (12346)] → 2 hits).
- The container kind comes from the run flag, else from the header cardinality
  (`format.md` §2.2). For a run container, the header cardinality is otherwise
  ignored.

### 3.5 Negative values (after validation)
If the bitmap is non-empty and its largest unsigned value has bit 31 set (any
container key ≥ 0x8000):
chain `query_shard_exception` "failed to create query: [bitmap_terms] query on [integer] field only supports non-negative values (0 to 2147483647)"
→ `illegal_argument_exception` "[bitmap_terms] query on [integer] field only supports non-negative values (0 to 2147483647)"
([Y30], [P:dec#negative {5, 2^31}], [P:dec#negative {-1}], [P:dec#65536 containers (key 0xFFFF present)]).

---

## 4. 32-bit structural validation (integer field)

This runs after a successful read ([M] `IntBitmap.deserialize`). Any violation →
cause `illegal_argument_exception` / `the bitmap's internal structure is not valid`
(under the "not a valid serialized RoaringBitmap" wrapper). The rules the probes
establish are below. A run is stored as `(s, l)` and covers `s … s+l`, so its
end is `e = s + l` and its length is `l + 1`.

| Rule | Rejected | Accepted |
|---|---|---|
| V1 keys strictly increasing | [P:dec#keys unsorted], [P:dec#keys duplicate] | |
| V2 array values strictly increasing | [P:dec#array unsorted] `[10,5]`, [P:dec#array duplicate] `[5,5]` | [P:dec#array value 65535] |
| V3 bitmap: the number of set bits equals the header cardinality | [P:dec#bitmap card mismatch (declared 5001, actual 5000)], [P:dec#bitmap card mismatch (declared 5001, actual 5002)], [P:dec#bitmap declared 5000, actual 100], [P:dec#array-shaped body, declared card 5000 (10000 bytes)] | [P:dec#bitmap declared 5000, actual 5000 (valid)] |
| V4 run: nruns ≥ 1 | [P:dec#run zero runs] | |
| V5 run: runs in ascending order, **separated by at least one missing value**: `s(i) ≥ e(i−1) + 2`. Overlapping, unsorted, duplicate and touching runs are rejected | [P:dec#run overlapping], [P:dec#run unsorted], [P:dec#run duplicate], [P:dec#run adjacent (touching)] `[(0,4),(5,4)]` | [P:dec#run c4 r2 [(0,1),(10,1)]] |
| V6 run: nruns ≤ 2047 | [P:dec#run 2048 runs] (single values), [P:dec#run 2048 x len2 (c4096)], [P:dec#run 2048 x len3 (c6144)], [P:dec#run 2048 x len20 (c40960)], [P:dec#run 3000 x len10 (c30000)] | [P:dec#run 2047 x len3 (c6141)], [P:dec#run 2047 x len2 (c4094)], [P:dec#run 2047 runs: 2046 singletons + run 5000] |
| V7 run: `2·nruns ≤ C`, where C = Σ(l + 1) is computed from the runs and the header cardinality is ignored. Equality is accepted | [P:dec#run c1 r1 [(5,0)]], [P:dec#run (65535,0) c1], [P:dec#run c2 r2 declared card 100] (header 100 does not help), [P:dec#run non-canonical (better as array)] `[(1,0),(5,0),(9,0)]` | [P:dec#run c2 r1 [(100,1)]] (2 = 2), [P:dec#run c4 r2 [(0,1),(10,1)]] (4 = 4), [P:dec#run c3 r1 [(100,2)] tie], [P:dec#run [(0,0),(10,5)] c7 r2] (it has a single-value run), [P:dec#run 1000 singletons + 1 run 3000], [P:dec#run 1 x len3 + 2046 x len2 (c4095 r2047)] |

Not checked: canonical array/bitmap choice, header cardinality of run containers,
offsets, trailing bytes, runs extending past 65535 (C still counts the values
past 65535: `(65535,1)` has C = 2 and passes V7), unused flag bits, cookie 12347
with no runs, an empty bitmap. See `format.md` §2.3.

An equivalent statement of V6 and V7: a run container is valid only if
its serialised size `2 + 4·nruns` is at most 8192 and at most `2 + 2·C`.

---

## 5. 64-bit read stage (long field)

The bytes are read as a stream ([M] `LongBitmap.deserializePortable`). Truncation
reports `e_o_f_exception` / `null`, never `buffer_underflow_exception`.

| # | Condition | Cause (type / reason) | Evidence |
|---|---|---|---|
| L1 | fewer than 8 bytes for the count | `e_o_f_exception` / `null` | [P:dec#empty string] (long), [P:dec#7 bytes] |
| L2 | count read as `i64`. If ≤ 0, no buckets are read. Otherwise that many buckets are read; there is no upper limit | — | [P:dec#count -1] (accepted, 0 hits), [P:dec#count 2^32] (EOF) |
| L3 | fewer than 4 bytes for a bucket's high key, or a short inner bitmap anywhere (cookie, n, flags, header, offsets, bodies) | `e_o_f_exception` / `null` | [P:dec#count 2, 1 bucket present], [P:dec#count 1, key only], [P:dec#count 1, key + 2 bytes], [P:dec#64 key + 3 bytes 3a 30 00], [P:dec#64 key + 12346 + 3 count bytes], [P:dec#64 key + 12346 n=1 + 3 header bytes], [P:dec#count 1, bucket truncated], [P:dec#64 inner 12347 n=4 truncated offsets] (offsets short → EOF here, unlike R4), [P:dec#64 yaml 32-bit sent to long] |
| L4 | inner cookie neither low-16 = 12347 nor exactly 12346 | `i_o_exception` / `org.roaringbitmap.InvalidRoaringFormat: I failed to find a valid cookie.` (no number, unlike R2e) | [P:dec#inner bad cookie], [P:dec#64 inner cookie 0x0001303A], [P:dec#32-bit bitmap sent to long], [P:dec#64 key + 4 bytes 00 0a 00 00] |
| L5 | inner 12346 with n > 65536 | `i_o_exception` / `org.roaringbitmap.InvalidRoaringFormat: Size too large` | [P:dec#64 inner count 65537] |
| L6 | inner 12346 with n < 0 | `negative_array_size_exception` / n in decimal (`-1`) | [P:dec#64 inner count 0xFFFFFFFF] |
| L7 | bytes remain after the last bucket (k of them) | `illegal_argument_exception` / `found k trailing byte(s) after a valid 64-bit RoaringBitmap; the value is malformed` ([M] `LongBitmap`) | [Y30], [P:dec#trailing bytes] (`found 3 …`), [P:dec#count 0 + trailing] (`found 1 …`), [P:dec#64 count -1 + bucket bytes] (`found 22 …`) |
| L8 | a non-empty bucket whose first container is a run container with zero runs, followed by another container | `no_such_element_exception` / `Empty run` | [P:dec#64 inner run zero runs + other], [P:dec#64 inner run zero runs + other (full chain)]. Alone, the same zero-run container gives an empty bitmap: [P:dec#64 inner run zero runs alone] |

Every row has the chain `query_shard_exception` "failed to create query: [bitmap_terms] query value is not a valid serialized 64-bit RoaringBitmap in the portable format" → `illegal_argument_exception` (same reason) → cause.
A verbatim example is in `probes/verbatim-error-responses.json` (case `empty string`, field `big`).

Bucket handling (unsorted and duplicate keys, empty buckets): `format.md` §3.2.
None of these are errors.

### 5.3 Negative values
If any non-empty bucket has a high key ≥ 0x80000000:
chain `query_shard_exception` "failed to create query: [bitmap_terms] query on [long] field only supports non-negative values (0 to 9223372036854775807)"
→ `illegal_argument_exception` (same reason) ([Y30], [P:dec#high key 0x80000000 (negative)],
[P:dec#high key 0xFFFFFFFF + 0]). An **empty** bucket with such a key is ignored
([P:dec#64 neg key with empty bitmap + bucket0], 1 hit).

---

## 6. 64-bit: malformed inner bitmaps are accepted (no validation)

The long path does not validate the buckets' 32-bit bitmaps ([M]: no validation
call follows `deserializePortable`). Inputs that §4 rejects on an integer field
are therefore accepted on a long field. What they then match comes from a merge
over a malformed iterator (OPEN-1 in `format.md`). Observed matches in `zz-rb-wrap`:

| Inner bitmap (bucket 0 unless stated) | Matched `big` values | Evidence |
|---|---|---|
| array `[10, 5]` (unsorted) | 10 | [P:dec#64 inner array unsorted values] |
| keys unsorted: key 1 `{5}`, then key 0 `{10}` | 65541 | [P:dec#64 inner keys unsorted values] |
| duplicate key 0: `{5}` then `{10}` | 5, 10 | [P:dec#64 inner dup keys] |
| run `[(0,10),(5,10)]` (overlapping) | 0…15 | [P:dec#64 inner run overlapping values] |
| run `(65530, 10)` (past 65535) | 65530…65540: **spills into key 1**, unlike the 32-bit case | [P:dec#64 inner run wrap (65530,10)] |
| bitmap, declared 5001, bits 0…4999 | all docs 0…20 | [P:dec#64 inner bitmap card mismatch values] |
| run with zero runs, alone | nothing | [P:dec#64 inner run zero runs alone] |
| run `[(1,0),(5,0),(9,0)]` (fails V7) | 1, 5, 9 | [P:dec#64 inner non-canonical run [(1,0),(5,0),(9,0)]] |
| 12346 with bogus offsets | 5, 10 | [P:dec#64 inner 12346 bogus offsets] |

Earlier counts in `zz-rb-err` agree: [P:dec#inner array unsorted] 1 hit,
[P:dec#inner keys unsorted] 0, [P:dec#inner run overlapping] 4,
[P:dec#inner bitmap card mismatch] 4, [P:dec#inner run zero runs] 0.

---

## 7. `roaring_bitmap` aggregation errors

- **Negative field value** (doc values path and `index_terms` path alike). HTTP 400,
  verbatim from [P] `verbatim-error-responses.json` (`negative value, field v`):
  ```json
  {"error":{"root_cause":[{"type":"illegal_argument_exception",
     "reason":"[roaring_bitmap] aggregation only supports non-negative values, but field produced [-5]"}],
   "type":"search_phase_execution_exception","reason":"all shards failed","phase":"query","grouped":true,
   "failed_shards":[{"shard":0,"index":"zz-rb-neg","node":"yXmi4HLgQ0qpqCT0bZXuYg",
     "reason":{"type":"illegal_argument_exception",
       "reason":"[roaring_bitmap] aggregation only supports non-negative values, but field produced [-5]"}}],
   "caused_by":{"type":"illegal_argument_exception",
     "reason":"[roaring_bitmap] aggregation only supports non-negative values, but field produced [-5]",
     "caused_by":{"type":"illegal_argument_exception",
       "reason":"[roaring_bitmap] aggregation only supports non-negative values, but field produced [-5]"}}},
   "status":400}
  ```
  For a long field: `… but field produced [-9223372036854775808]`. On the
  `index_terms` match_all path the reported value is the **smallest** term
  (`[-7]` for values `[-7, 4]`). On the doc-values path it is the first negative
  value met ([M] `RoaringBitmapAggregator`; probe docs `{"v":[3,-5]}` → `[-5]`).
- **Integer and long results in one reduce** (multi-index search where the
  field is `integer` in one index and `long` in another). HTTP 400, verbatim:
  ```json
  {"error":{"root_cause":[],"type":"search_phase_execution_exception","reason":"","phase":"fetch",
   "grouped":true,"failed_shards":[],
   "caused_by":{"type":"illegal_argument_exception",
     "reason":"[roaring_bitmap] aggregation cannot reduce [integer] and [long] field results together"}},
   "status":400}
  ```
  ([P:empty#integer index + long index]).
- Other aggregation refusals (nested under a multi-bucket parent, unsupported
  field types) are ES-module messages in [M] and [Y40], outside this spec.

---

## 8. OPEN items

- **OPEN-6.** L8 was established only for "zero-run container first, another
  container after it". Other positions of a zero-run container in a non-empty
  bucket were not probed.
- **OPEN-7.** Several shards failing with *different* causes. The `grouped`
  failure list of a multi-shard index is the generic ES behaviour and was probed
  here only with one shard.
- See also `format.md` §6 (OPEN-1 to OPEN-5).
