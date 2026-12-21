# SPDX-License-Identifier: AGPL-3.0-only
# Method: original.
"""Disk differential (TESTING.md L2): run the same write scenario against a
live ES 9.6.0 (:9200) and cz-node (:9201) and compare what lands on disk.

Usage: python -I diff_disk.py --cz-data <cz indices dir> [--es-data <dir>]
                              <index-name> <scenario>

Three checks, for every shard of the index (one, unless the scenario
names a shard count in SHARDS):
  1. after every step, the shard's index directory holds the same file
     names (segments, gen'd doc-values updates, commit points);
  2. at the end, lucene-dump of both directories is identical once segment
     ids and uuids are masked;
  3. every file (compound files expanded) is byte-identical with the codec
     header id, its repeats inside embedded headers and the footer checksum
     masked.

Expected byte differences, reported but not failing:
  .si             diagnostics (DIVERGENCES D-0002)
  _N_G.fnm        gen'd field infos, and the field infos of merged segments:
                  both copy attribute maps read from disk, which
                  Elasticsearch interns with Map.copyOf, so the order of two
                  keys sharing a HashMap bucket varies with each node start;
                  compared as maps per field instead
Scenarios with auto-generated ids differ in every file holding an _id; for
them the dump masks 15-byte ids and the byte check is informational.

ES keeps documents it is still buffering in _N.fdt/_N.fdm and _N.tvd/_N.tvm,
the vector files of the fields it met (.vec, .vemf, .vfi, .vem, .vex) and temp
files before the segment exists; those are left out of the per-step listing.
"""
import argparse
import base64
import json
import os
import re
import struct
import subprocess
import sys
import time
import urllib.error
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
HEADER_MAGIC = 0x3FD76C17
FOOTER_LEN = 16

BULK = '{"index":{"_id":"1"}}\n{"n":1,"t":"a"}\n{"index":{"_id":"2"}}\n{"n":2,"t":"b"}\n'
MAPPING = {"properties": {"n": {"type": "long"}, "t": {"type": "keyword"}, "x": {"type": "long"}, "s": {"type": "text"}}}

# (label, method, path under the index, JSON body, raw NDJSON body)
SCENARIOS = {
    # refresh / overwrite / delete / flush in separate segments
    "probe": [
        ("index 1,2", "POST", "/_bulk", None, BULK),
        ("refresh", "POST", "/_refresh", None, None),
        ("overwrite 1", "PUT", "/_doc/1", {"n": 10, "t": "a2"}, None),
        ("refresh", "POST", "/_refresh", None, None),
        ("delete 2", "DELETE", "/_doc/2", None, None),
        ("delete missing 3", "DELETE", "/_doc/3", None, None),
        ("refresh", "POST", "/_refresh", None, None),
        ("flush", "POST", "/_flush", None, None),
        ("overwrite 1 again", "PUT", "/_doc/1", {"n": 11}, None),
        ("flush", "POST", "/_flush", None, None),
    ],
    # updates inside one buffer, a tombstone-only segment, a field first
    # seen in a later segment
    "buffer": [
        ("index 1,2", "POST", "/_bulk", None, BULK),
        ("overwrite 1", "PUT", "/_doc/1", {"n": 3, "t": "c"}, None),
        ("get 1", "GET", "/_doc/1", None, None),
        ("delete 1", "DELETE", "/_doc/1", None, None),
        ("delete 1 again", "DELETE", "/_doc/1", None, None),
        ("refresh", "POST", "/_refresh", None, None),
        ("delete 2 (alone)", "DELETE", "/_doc/2", None, None),
        ("delete 9 (alone)", "DELETE", "/_doc/9", None, None),
        ("refresh", "POST", "/_refresh", None, None),
        ("create 1", "PUT", "/_create/1", {"n": 4, "t": "d"}, None),
        ("index 5 with field x", "PUT", "/_doc/5", {"n": 5, "x": 1}, None),
        ("flush", "POST", "/_flush", None, None),
        ("overwrite 5", "PUT", "/_doc/5", {"n": 6}, None),
        ("refresh", "POST", "/_refresh", None, None),
        ("overwrite 5 again", "PUT", "/_doc/5", {"n": 7}, None),
        ("refresh", "POST", "/_refresh", None, None),
        ("flush", "POST", "/_flush", None, None),
    ],
    # realtime gets: the first one switches on translog-location tracking,
    # later ones read unrefreshed documents from the translog
    "gets": [
        ("index 1", "PUT", "/_doc/1", {"n": 1}, None),
        ("get 1 (first)", "GET", "/_doc/1", None, None),
        ("index 2", "PUT", "/_doc/2", {"n": 2}, None),
        ("get 2 (tracked)", "GET", "/_doc/2", None, None),
        ("get 1 (refreshed)", "GET", "/_doc/1", None, None),
        ("overwrite 1", "PUT", "/_doc/1", {"n": 3}, None),
        ("get 1 (tracked)", "GET", "/_doc/1", None, None),
        ("get 7 (missing)", "GET", "/_doc/7", None, None),
        ("refresh", "POST", "/_refresh", None, None),
        ("get 1 (refreshed)", "GET", "/_doc/1", None, None),
        ("delete 2", "DELETE", "/_doc/2", None, None),
        ("get 2 (deleted)", "GET", "/_doc/2", None, None),
        ("index 3", "PUT", "/_doc/3", {"n": 4}, None),
        ("flush", "POST", "/_flush", None, None),
        ("get 3", "GET", "/_doc/3", None, None),
    ],
    # auto-generated ids: appends outside safe access make the version map
    # unsafe; the next explicit-id write or realtime get refreshes first
    "autoid": [
        ("auto 1", "POST", "/_doc", {"n": 1}, None),
        ("auto 2", "POST", "/_doc", {"n": 2}, None),
        ("index x", "PUT", "/_doc/x", {"n": 3}, None),
        ("auto 3", "POST", "/_doc", {"n": 4}, None),
        ("get x", "GET", "/_doc/x", None, None),
        ("auto 4", "POST", "/_doc", {"n": 5}, None),
        ("refresh", "POST", "/_refresh", None, None),
        ("auto 5", "POST", "/_doc", {"n": 6}, None),
        ("get x", "GET", "/_doc/x", None, None),
        ("auto 6", "POST", "/_doc", {"n": 7}, None),
        ("refresh", "POST", "/_refresh", None, None),
        ("refresh", "POST", "/_refresh", None, None),
        ("auto 7", "POST", "/_doc", {"n": 8}, None),
        ("delete missing", "DELETE", "/_doc/zz", None, None),
        ("auto 8", "POST", "/_doc", {"n": 9}, None),
        ("get missing", "GET", "/_doc/zz", None, None),
        ("bulk auto+x", "POST", "/_bulk", None, '{"index":{}}\n{"n":10}\n{"index":{"_id":"x"}}\n{"n":11}\n'),
        ("flush", "POST", "/_flush", None, None),
    ],
    # values that index no tokens: an empty text string is in the field
    # infos and the norms (norm 0) but not in the terms dictionary, and its
    # field gets no postings-format attributes while no document has terms;
    # an empty keyword is the empty term
    "empty": [
        ("empty text", "PUT", "/_doc/1", {"n": 1, "s": ""}, None),
        ("refresh", "POST", "/_refresh", None, None),
        ("text and empty keyword", "PUT", "/_doc/2", {"s": "alpha beta", "t": ""}, None),
        ("empty text again", "PUT", "/_doc/3", {"s": ""}, None),
        ("refresh", "POST", "/_refresh", None, None),
        ("keyword only", "PUT", "/_doc/4", {"t": "a"}, None),
        ("flush", "POST", "/_flush", None, None),
    ],
}
RANDOM_IDS = {"autoid"}

# a three-shard index: documents reach the shard their id or routing
# hashes to (Murmur3 over UTF-16, modulo the shard count), and each shard
# keeps its own segments, sequence numbers and commits
SCENARIOS["shards"] = [
    ("index 1..9", "POST", "/_bulk", None, "".join(
        '{"index":{"_id":"%d"}}\n{"n":%d,"t":"v%d"}\n' % (i, i, i % 4) for i in range(1, 10))),
    ("index routed", "POST", "/_bulk", None,
     '{"index":{"_id":"r1","routing":"abc"}}\n{"n":20}\n{"index":{"_id":"r2","routing":"abc"}}\n{"n":21}\n'
     '{"index":{"_id":"u","routing":"\u00fcn\u00efc\u00f8d\u00e9"}}\n{"n":22,"s":"routed text"}\n'),
    ("refresh", "POST", "/_refresh", None, None),
    ("overwrite 4", "PUT", "/_doc/4", {"n": 40, "t": "w"}, None),
    ("delete 8", "DELETE", "/_doc/8", None, None),
    ("delete r1 routed", "DELETE", "/_doc/r1?routing=abc", None, None),
    ("delete r2 unrouted (other shard)", "DELETE", "/_doc/r2", None, None),
    ("get u routed", "GET", "/_doc/u?routing=%C3%BCn%C3%AFc%C3%B8d%C3%A9", None, None),
    ("refresh", "POST", "/_refresh", None, None),
    ("flush", "POST", "/_flush", None, None),
    ("index 10", "PUT", "/_doc/10", {"n": 10}, None),
    ("flush", "POST", "/_flush", None, None),
]
SHARDS = {"shards": 3}

# ip, half_float and binary fields: 16-byte ip points with SORTED_SET doc
# values, 2-byte half-float points with SORTED_NUMERIC doc values (the
# stored field keeps the parsed float), BINARY doc values (each document's
# values sorted and deduplicated) next to stored bytes
SCENARIOS["types"] = [
    ("index 1..3", "POST", "/_bulk", None,
     '{"index":{"_id":"1"}}\n{"ip":"192.168.0.1","h":1.0,"b":"YWJj","f":1.5,"d":2.5}\n'
     '{"index":{"_id":"2"}}\n{"ip":["::1","10.0.0.1"],"ip_s":"fe80::1","h":[0.1,65504],'
     '"b":["YQ==","YWJj","YQ=="],"b0":"AAEC","f":[-0.0,3e38],"d":1e300}\n'
     '{"index":{"_id":"3"}}\n{"h":-2.5,"ip":"2001:db8::ff00:42:8329","ip_s":"::ffff:1.2.3.4"}\n'),
    ("refresh", "POST", "/_refresh", None, None),
    ("empty binary", "PUT", "/_doc/4", {"b": "", "ip": "1.2.3.4", "h": 0.0001}, None),
    ("flush", "POST", "/_flush", None, None),
]
SETTINGS = {}
MAPPINGS = {"types": {"properties": {
    "ip": {"type": "ip"},
    "ip_s": {"type": "ip", "store": True, "doc_values": False},
    "h": {"type": "half_float", "store": True},
    "b": {"type": "binary", "doc_values": True, "store": True},
    "b0": {"type": "binary", "store": True},
    "f": {"type": "float"},
    "d": {"type": "double"},
}}}



def _geo_bulk(n, start):
    """Deterministic points (an LCG) in every geo_point form."""
    seed = 12345 + start
    lines = []

    def rnd():
        nonlocal seed
        seed = (seed * 6364136223846793005 + 1442695040888963407) % (1 << 64)
        return (seed >> 11) / float(1 << 53)

    for i in range(start, start + n):
        lat = round(rnd() * 180 - 90, 6)
        lon = round(rnd() * 360 - 180, 6)
        forms = [{"lat": lat, "lon": lon}, [lon, lat], f"{lat},{lon}", f"POINT ({lon} {lat})"]
        doc = {"g": forms[i % 4], "n": i}
        if i % 3 == 0:
            doc["g_s"] = [[lon, lat], {"lat": -lat, "lon": -lon}]
        if i % 5 == 0:
            doc["g_nodv"] = forms[(i + 1) % 4]
            doc["g_dv"] = forms[(i + 2) % 4]
        if i % 7 == 0:
            doc["g_im"] = [lon * 3, lat + 100.0]
        lines.append('{"index":{"_id":"%d"}}' % i)
        lines.append(json.dumps(doc))
    return "\n".join(lines) + "\n"


# geo_point: 2-dimension LatLonPoint BKD trees (more points than one leaf
# holds) beside a 1-dimension long point, SORTED_NUMERIC doc values of the
# packed lat/lon, stored "lat, lon" strings, _field_names for the field
# without doc values and normalized ignore_malformed values
SCENARIOS["geo"] = [
    ("index 0..1199", "POST", "/_bulk", None, _geo_bulk(1200, 0)),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 1200..1299", "POST", "/_bulk", None, _geo_bulk(100, 1200)),
    ("geohash and z", "PUT", "/_doc/z", {"g": "u4pruydqqvj", "g_s": [1.5, 2.5, 3.5], "g_nodv": "POINT Z (1 2 3)"}, None),
    ("point empty", "PUT", "/_doc/e", {"g": "POINT EMPTY", "g_s": "point empty", "g_im": "POINT EMPTY # (0, 0)"}, None),
    ("flush", "POST", "/_flush", None, None),
]
MAPPINGS["geo"] = {"properties": {
    "g": {"type": "geo_point"},
    "g_s": {"type": "geo_point", "store": True},
    "g_nodv": {"type": "geo_point", "doc_values": False},
    "g_dv": {"type": "geo_point", "index": False},
    "g_im": {"type": "geo_point", "ignore_malformed": True, "store": True},
    "n": {"type": "long"},
}}

# text fields under the pre-built analyzers: one token per value (keyword,
# the empty value included), Java whitespace and letter runs cut at 255
# chars, lowercasing, stop words whose positions still count (trailing ones
# through end()) across multi-valued fields with the 100 position gap
def _text_bulk():
    vals = [
        "The Quick brown fox", "the fox and the hound the", "", "Fox\u00a0Den  \u0130stanbul \u00c9COLE 42",
        "a" * 300 + " b", "x2y foo_bar it's", ["quick fox", "brown dog the"], ["", "a an the"],
    ]
    lines = []
    for i, v in enumerate(vals):
        lines.append('{"index":{"_id":"%d"}}' % i)
        lines.append(json.dumps({"k": v, "w": v, "s": v, "st": v, "std": v, "wd": v}))
    return "\n".join(lines) + "\n"


# completion fields (Completion104: Lucene104 postings with payloads under
# the format's suffix, the suggester FSTs in .lkp, their index in .cmp):
# strings, arrays, objects with weights (as numbers and strings), the same
# input twice (the heavier weight kept), inputs analyzing alike (dedup
# bytes), blank inputs (_ignored), truncation at max_input_length (a
# surrogate pair kept whole), separators and position increments dropped
def _completion_bulk(start, n):
    words = ["Nirvana", "Nevermind", "nevermind", "NEVERMIND!", "the fox", "Fox the", "a b c", "\u00e9cole", "\U0001F600 smile"]
    lines = []
    for i in range(start, start + n):
        lines.append('{"index":{"_id":"%d"}}' % i)
        w = words[i % len(words)]
        doc = {
            "c": w if i % 3 == 0 else [w, words[(i + 1) % len(words)]] if i % 3 == 1 else {"input": [w, w + " %d" % i], "weight": i * 7 % 100},
            "cs": {"input": w, "weight": str(i % 13)},
            "cp": [w, "the " + w],
            "cm": w + "\U0001F600" * 3,
        }
        if i % 5 == 0:
            doc["c"] = [{"input": w, "weight": 3}, {"input": w, "weight": 9}, w, "  "]
        lines.append(json.dumps(doc))
    return "\n".join(lines) + "\n"


SCENARIOS["completion"] = [
    ("index 0..39", "POST", "/_bulk", None, _completion_bulk(0, 40)),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 40..59", "POST", "/_bulk", None, _completion_bulk(40, 20)),
    ("blank only", "PUT", "/_doc/b", {"c": ["", " "], "cs": "x"}, None),
    ("refresh", "POST", "/_refresh", None, None),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("one more", "PUT", "/_doc/z", {"c": "zebra", "cm": "abcdefghij"}, None),
    ("flush", "POST", "/_flush", None, None),
]
MAPPINGS["completion"] = {"properties": {
    "c": {"type": "completion", "fields": {"k": {"type": "keyword"}}},
    "cs": {"type": "completion", "analyzer": "standard", "preserve_separators": False},
    "cp": {"type": "completion", "analyzer": "stop", "preserve_position_increments": False},
    "cm": {"type": "completion", "analyzer": "keyword", "max_input_length": 9},
}}

SCENARIOS["analyzers"] = [
    ("index 0..7", "POST", "/_bulk", None, _text_bulk()),
    ("refresh", "POST", "/_refresh", None, None),
    ("one more", "PUT", "/_doc/8", {"k": "K", "w": "w W", "s": "S s", "st": "the end", "std": "Std", "wd": "w d"}, None),
    ("flush", "POST", "/_flush", None, None),
]
MAPPINGS["analyzers"] = {"properties": {
    "k": {"type": "text", "analyzer": "keyword"},
    "w": {"type": "text", "analyzer": "whitespace", "store": True},
    "s": {"type": "text", "analyzer": "simple", "index_options": "freqs"},
    "st": {"type": "text", "analyzer": "stop", "position_increment_gap": 7},
    "std": {"type": "text", "analyzer": "standard", "search_analyzer": "stop"},
    "wd": {"type": "text", "analyzer": "whitespace", "norms": False, "index_options": "docs"},
}}


# text fields under analyzers the index configures: custom chains of the
# ported tokenizers and filters (case folding, ASCII folding with the
# original kept at the same position, stop words, trim), their position
# and offset gaps across values, term vectors with positions and offsets
def _custom_bulk():
    vals = [
        "The \u00dcn\u00efcode Caf\u00e9 tests", ["a b c", "the \u00e9t\u00e9"], "", ["  padded  ", "x"],
        "\u0130STANBUL stra\u00dfe \ufb03 \u00bd", "ab" * 200, ["one", "", "two the"],
    ]
    lines = []
    for i, v in enumerate(vals):
        lines.append('{"index":{"_id":"%d"}}' % i)
        lines.append(json.dumps({"c": v, "f": v, "k": v, "tv": v, "d": v}))
    return "\n".join(lines) + "\n"


# text fields indexing offsets in their postings (the .pay file): one
# term past a full 256-position block, offset lengths repeating and
# changing, multi-valued gaps, beside term vectors; a merge re-encodes
# them
def _offsets_bulk(start, n):
    lines = []
    for i in range(start, start + n):
        long = " ".join("aa" if k % 3 == 0 else "a" for k in range(300 + i))
        vals = [long, ["fox jumps", "the lazy fox", ""], "b \u00e9t\u00e9 b", ["x"] * (i % 3 + 1)]
        v = vals[i % len(vals)]
        lines.append('{"index":{"_id":"%d"}}' % i)
        lines.append(json.dumps({"o": v, "ov": v, "p": v}))
    return "\n".join(lines) + "\n"


SCENARIOS["offsets"] = [
    ("index 0..5", "POST", "/_bulk", None, _offsets_bulk(0, 6)),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 6..13", "POST", "/_bulk", None, _offsets_bulk(6, 8)),
    ("refresh", "POST", "/_refresh", None, None),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("flush", "POST", "/_flush", None, None),
]
# the flushed segments alone
SCENARIOS["offsets_flush"] = SCENARIOS["offsets"][:4] + SCENARIOS["offsets"][5:]
MAPPINGS["offsets"] = {"properties": {
    "o": {"type": "text", "index_options": "offsets"},
    "ov": {"type": "text", "index_options": "offsets", "term_vector": "with_positions_offsets", "position_increment_gap": 5},
    "p": {"type": "text"},
}}
MAPPINGS["offsets_flush"] = MAPPINGS["offsets"]


SCENARIOS["custom_analyzers"] = [
    ("index 0..6", "POST", "/_bulk", None, _custom_bulk()),
    ("refresh", "POST", "/_refresh", None, None),
    ("one more", "PUT", "/_doc/7", {"c": "Last ONE", "f": ["fold \u00e7a", "ok"], "k": "Key", "tv": "z", "d": "Def"}, None),
    ("flush", "POST", "/_flush", None, None),
]
SETTINGS["custom_analyzers"] = {"index.analysis": {
    "analyzer": {
        "chain": {"type": "custom", "tokenizer": "standard", "filter": ["lowercase", "my_stop"],
                  "position_increment_gap": 5, "offset_gap": 4},
        "folding": {"tokenizer": "whitespace", "filter": ["keep_fold", "uppercase"]},
        "kw": {"type": "custom", "tokenizer": "my_kw", "filter": ["trim", "lowercase"]},
        "short": {"type": "standard", "max_token_length": 4, "stopwords": ["the"]},
        "default": {"type": "custom", "tokenizer": "letter", "filter": ["asciifolding", "lowercase"],
                    "position_increment_gap": 0},
    },
    "filter": {"my_stop": {"type": "stop", "stopwords": ["the", "a"]},
               "keep_fold": {"type": "asciifolding", "preserve_original": True}},
    "tokenizer": {"my_kw": {"type": "keyword", "buffer_size": 16}},
}}
MAPPINGS["custom_analyzers"] = {"properties": {
    "c": {"type": "text", "analyzer": "chain"},
    "f": {"type": "text", "analyzer": "folding", "store": True},
    "k": {"type": "text", "analyzer": "kw", "index_options": "freqs"},
    "tv": {"type": "text", "analyzer": "short", "term_vector": "with_positions_offsets"},
    "d": {"type": "text", "term_vector": "with_positions_offsets", "position_increment_gap": 3},
}}


# keyword normalizers: the normalized value is what the terms, the doc
# values and a stored field hold; ignore_above looks at the value as sent;
# a keyword multi-field of a text field normalizes too
def _normalizer_bulk():
    vals = [
        "Cr\u00e8me BR\u00dbL\u00c9E", ["  Padded  ", "x", "X"], "", ["Same", "SAME", "same"],
        "\u0130STANBUL stra\u00dfe", "Ab" * 20, ["one", "Two"],
    ]
    lines = []
    for i, v in enumerate(vals):
        lines.append('{"index":{"_id":"%d"}}' % i)
        lines.append(json.dumps({"l": v, "u": v, "t": v, "ia": v, "st": v, "dv": v, "txt": v}))
    return "\n".join(lines) + "\n"


SCENARIOS["keyword_normalizers"] = [
    ("index 0..6", "POST", "/_bulk", None, _normalizer_bulk()),
    ("refresh", "POST", "/_refresh", None, None),
    ("one more", "PUT", "/_doc/7", {"l": "Last ONE", "u": ["fold \u00e7a", "ok"], "txt": "Mixed Text"}, None),
    ("flush", "POST", "/_flush", None, None),
]
SETTINGS["keyword_normalizers"] = {"index.analysis": {
    "normalizer": {
        "up": {"type": "custom", "filter": ["asciifolding", "uppercase"]},
        "tl": {"type": "custom", "filter": ["trim", "lowercase"]},
    },
}}
MAPPINGS["keyword_normalizers"] = {"properties": {
    "l": {"type": "keyword", "normalizer": "lowercase"},
    "u": {"type": "keyword", "normalizer": "up"},
    "t": {"type": "keyword", "normalizer": "tl"},
    "ia": {"type": "keyword", "normalizer": "up", "ignore_above": 8},
    "st": {"type": "keyword", "normalizer": "lowercase", "store": True},
    "dv": {"type": "keyword", "normalizer": "up", "index": False},
    "txt": {"type": "text", "fields": {"raw": {"type": "keyword", "normalizer": "lowercase"}}},
}}


# synonym filters at index time: SynonymFilter stacks its outputs on the
# matched positions and spills multi-word ones onto the next positions,
# SynonymGraphFilter indexes a graph (position lengths are not indexed);
# chained filters, kept originals, positions across values, term vectors
# with positions and offsets, a stored field
def _synonym_bulk():
    vals = [
        "the big apple and NYC", ["a b c", "x"], "", ["quick fox", "new york city rocks"],
        "b a b a", "ny sf la", ["one", "the quick big apple"],
    ]
    lines = []
    for i, v in enumerate(vals):
        lines.append('{"index":{"_id":"%d"}}' % i)
        lines.append(json.dumps({"s": v, "g": v, "c": v, "w": v}))
    return "\n".join(lines) + "\n"


SCENARIOS["synonym_filters"] = [
    ("index 0..6", "POST", "/_bulk", None, _synonym_bulk()),
    ("refresh", "POST", "/_refresh", None, None),
    ("one more", "PUT", "/_doc/7", {"s": "nyc", "g": ["sf", "big apple"], "c": "fast", "w": "c x"}, None),
    ("flush", "POST", "/_flush", None, None),
]
SETTINGS["synonym_filters"] = {"index.analysis": {
    "filter": {
        "syn": {"type": "synonym", "synonyms": ["big apple, nyc, new york city", "quick => fast", "a, b"]},
        "sg": {"type": "synonym_graph", "synonyms": ["ny, new york", "sf => san francisco", "a b, x"]},
        "fast": {"type": "synonym", "synonyms": ["fast, rapid, speedy"], "expand": False},
        "wn": {"type": "synonym", "format": "wordnet", "synonyms": [
            "s(100000001,1,'c',n,1,0).", "s(100000001,2,'x y',n,1,0)."]},
    },
    "analyzer": {
        "a_syn": {"tokenizer": "whitespace", "filter": ["lowercase", "syn"]},
        "a_sg": {"tokenizer": "standard", "filter": ["sg"], "position_increment_gap": 7},
        "a_chain": {"tokenizer": "whitespace", "filter": ["syn", "fast"]},
        "a_wn": {"tokenizer": "whitespace", "filter": ["wn"]},
    },
}}
MAPPINGS["synonym_filters"] = {"properties": {
    "s": {"type": "text", "analyzer": "a_syn", "store": True},
    "g": {"type": "text", "analyzer": "a_sg", "term_vector": "with_positions_offsets"},
    "c": {"type": "text", "analyzer": "a_chain", "term_vector": "with_positions"},
    "w": {"type": "text", "analyzer": "a_wn", "index_options": "positions"},
}}


def _vector_bulk(start, n, every):
    """Deterministic vectors (an LCG); `every` chooses which documents hold
    each field, so segments come out dense and sparse."""
    seed = 777 + start
    lines = []

    def rnd():
        nonlocal seed
        seed = (seed * 6364136223846793005 + 1442695040888963407) % (1 << 64)
        return (seed >> 11) / float(1 << 53)

    for i in range(start, start + n):
        doc = {"n": i}
        if i % every["v"] == 0:
            doc["v"] = [round(rnd() * 20 - 10, 4) for _ in range(5)]
        if i % every["u"] == 0:
            doc["u"] = [0.6, 0.8, 0.0] if i % 2 else [round(rnd() * 4 - 2, 3) for _ in range(3)]
        if i % every["l"] == 0:
            doc["l"] = [round(rnd() * 1000 - 500, 2) for _ in range(3)]
        if i % every["b"] == 0:
            doc["b"] = [int(rnd() * 255) - 127 for _ in range(4)]
        if i % every["bits"] == 0:
            doc["bits"] = [int(rnd() * 255) - 128 for _ in range(3)]
        if i % every["w"] == 0:
            doc["o"] = {"w": [round(rnd() * 2 - 1, 3) or 0.5, 1.0]}
        lines.append('{"index":{"_id":"%d"}}' % i)
        lines.append(json.dumps(doc))
    return "\n".join(lines) + "\n"


# indexed dense_vector fields of the flat type: each field its own
# ES93FlatVectorFormat instance (suffixes _0, _1, ... in the order the
# fields first appear), the generic format's .vfi beside Lucene's flat
# .vemf/.vec (float data aligned to 64 bytes, byte data to 4), dense and
# sparse fields (IndexedDISI and the ordinal-to-doc table), cosine float
# vectors normalized with their magnitude in a float doc value
SCENARIOS["vectors"] = [
    ("index 0..39", "POST", "/_bulk", None, _vector_bulk(0, 40, {"v": 1, "u": 3, "l": 7, "b": 2, "bits": 5, "w": 4})),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 40..49", "POST", "/_bulk", None, _vector_bulk(40, 10, {"v": 2, "u": 1, "l": 1, "b": 1, "bits": 1, "w": 100})),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 50..2049", "POST", "/_bulk", None, _vector_bulk(50, 2000, {"v": 1, "u": 9, "l": 1, "b": 3, "bits": 700, "w": 1})),
    ("flush", "POST", "/_flush", None, None),
]
MAPPINGS["vectors"] = {"properties": {
    "n": {"type": "long"},
    "v": {"type": "dense_vector", "dims": 5, "similarity": "cosine", "index_options": {"type": "flat"}},
    "u": {"type": "dense_vector", "dims": 3, "similarity": "cosine", "index_options": {"type": "flat"}},
    "l": {"type": "dense_vector", "dims": 3, "similarity": "l2_norm", "index_options": {"type": "flat", "on_disk_merge": True}},
    "b": {"type": "dense_vector", "dims": 4, "element_type": "byte", "similarity": "dot_product",
          "index_options": {"type": "flat"}},
    "bits": {"type": "dense_vector", "dims": 24, "element_type": "bit", "similarity": "l2_norm", "index_options": {"type": "flat"}},
    "o": {"properties": {"w": {"type": "dense_vector", "dims": 2, "similarity": "max_inner_product",
                               "index_options": {"type": "flat"}}}},
}}


# the hnsw index type and the default format of byte and bit fields
# (ES93HnswVectorsFormat): the flat files under each field's suffix, then
# the HNSW .vem and .vex; every segment stays below the size that makes a
# graph worth building (1043 vectors with the default threshold), so the
# metadata records no graph levels
SCENARIOS["hnsw"] = [
    ("index 0..39", "POST", "/_bulk", None, _vector_bulk(0, 40, {"v": 1, "u": 3, "l": 7, "b": 2, "bits": 5, "w": 4})),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 40..1039", "POST", "/_bulk", None, _vector_bulk(40, 1000, {"v": 1, "u": 9, "l": 1, "b": 3, "bits": 700, "w": 1})),
    ("flush", "POST", "/_flush", None, None),
]
MAPPINGS["hnsw"] = {"properties": {
    "n": {"type": "long"},
    "v": {"type": "dense_vector", "dims": 5, "similarity": "cosine", "index_options": {"type": "hnsw"}},
    "u": {"type": "dense_vector", "dims": 3, "similarity": "cosine", "index_options": {"type": "hnsw", "m": 8}},
    "l": {"type": "dense_vector", "dims": 3, "similarity": "l2_norm",
          "index_options": {"type": "hnsw", "m": 24, "ef_construction": 50, "on_disk_merge": True}},
    "b": {"type": "dense_vector", "dims": 4, "element_type": "byte", "similarity": "dot_product"},
    "bits": {"type": "dense_vector", "dims": 24, "element_type": "bit", "similarity": "l2_norm"},
    "o": {"properties": {"w": {"type": "dense_vector", "dims": 2, "similarity": "max_inner_product",
                               "index_options": {"type": "hnsw", "flat_index_threshold": 2000}}}},
}}



def _quantized_bulk(start, n, every):
    """Float vectors for the scalar-quantized types: dimension counts on
    both sides of the 16 below which Lucene's dot product is a scalar loop
    (3, 4, 6) and through each part of its 8-lane body (24: tail only; 40:
    one unrolled step and a tail; 100: three steps and a scalar tail), and
    a field whose vectors are all equal (a zero deviation: the quantizer
    keeps its first interval)."""
    seed = 991 + start
    lines = []

    def rnd():
        nonlocal seed
        seed = (seed * 6364136223846793005 + 1442695040888963407) % (1 << 64)
        return (seed >> 11) / float(1 << 53)

    def vec(dims, scale):
        return [round(rnd() * 2 * scale - scale, 4) for _ in range(dims)]

    for i in range(start, start + n):
        doc = {"n": i}
        for name, dims, scale in (("q8", 3, 10), ("q8l", 24, 50), ("q8m", 40, 1), ("q4", 100, 3), ("q4f", 6, 200), ("d", 4, 5)):
            if i % every[name] == 0:
                doc[name] = vec(dims, scale)
        if i % every["c"] == 0:
            doc["c"] = [0.1, 0.2, 0.3]
        if i % every["w"] == 0:
            doc["o"] = {"w": vec(2, 1)}
        lines.append('{"index":{"_id":"%d"}}' % i)
        lines.append(json.dumps(doc))
    return "\n".join(lines) + "\n"


# the int8 and int4 index types (ES94ScalarQuantizedVectorsFormat for the
# flat ones, ES94HnswScalarQuantizedVectorsFormat over it for the HNSW
# ones) and the default type of a float field (int8_hnsw): the generic
# flat files, then Lucene's .vemq/.veq (each vector quantized against the
# segment's centroid, whose dot product with itself the metadata keeps),
# then for the HNSW types a .vem/.vex without graph levels
SCENARIOS["quantized"] = [
    ("index 0..39", "POST", "/_bulk", None,
     _quantized_bulk(0, 40, {"q8": 1, "q8l": 2, "q8m": 3, "q4": 1, "q4f": 5, "d": 1, "c": 1, "w": 4})),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 40..1039", "POST", "/_bulk", None,
     _quantized_bulk(40, 1000, {"q8": 1, "q8l": 1, "q8m": 7, "q4": 1, "q4f": 1, "d": 3, "c": 2, "w": 1})),
    ("flush", "POST", "/_flush", None, None),
]
MAPPINGS["quantized"] = {"properties": {
    "n": {"type": "long"},
    "q8": {"type": "dense_vector", "dims": 3, "similarity": "cosine", "index_options": {"type": "int8_hnsw"}},
    "q8l": {"type": "dense_vector", "dims": 24, "similarity": "l2_norm",
            "index_options": {"type": "int8_hnsw", "m": 12, "on_disk_rescore": True}},
    "q8m": {"type": "dense_vector", "dims": 40, "similarity": "max_inner_product",
            "index_options": {"type": "int8_flat", "on_disk_merge": True}},
    "q4": {"type": "dense_vector", "dims": 100, "similarity": "cosine", "index_options": {"type": "int4_hnsw"}},
    "q4f": {"type": "dense_vector", "dims": 6, "similarity": "l2_norm", "index_options": {"type": "int4_flat"}},
    "d": {"type": "dense_vector", "dims": 4, "similarity": "l2_norm"},
    "c": {"type": "dense_vector", "dims": 3, "similarity": "l2_norm", "index_options": {"type": "int8_flat"}},
    "o": {"properties": {"w": {"type": "dense_vector", "dims": 2, "similarity": "max_inner_product",
                               "index_options": {"type": "int4_hnsw", "flat_index_threshold": 2000}}}},
}}

# merges of scalar-quantized fields: the merged centroid is the inputs'
# centroids weighted by their vector counts for the flat formats (whose
# reader exposes its centroid) while no input has a deleted document;
# otherwise, and always for the HNSW formats, the mean of every input
# vector, deleted documents' included; every vector is quantized again
# against it. The last merge drops a deleted document the leases no longer
# retain (after one quiet retention lease sync) whose vector still counts.
SCENARIOS["merge_quantized"] = [
    ("index 0..39", "POST", "/_bulk", None,
     _quantized_bulk(0, 40, {"q8": 1, "q8l": 2, "q8m": 3, "q4": 1, "q4f": 5, "d": 1, "c": 1, "w": 4})),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 40..69", "POST", "/_bulk", None,
     _quantized_bulk(40, 30, {"q8": 1, "q8l": 3, "q8m": 1, "q4": 2, "q4f": 1, "d": 1, "c": 1, "w": 1})),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 70..89", "POST", "/_bulk", None,
     _quantized_bulk(70, 20, {"q8": 2, "q8l": 1, "q8m": 1, "q4": 1, "q4f": 3, "d": 1, "c": 4, "w": 2})),
    ("refresh", "POST", "/_refresh", None, None),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("index 90..109", "POST", "/_bulk", None,
     _quantized_bulk(90, 20, {"q8": 1, "q8l": 1, "q8m": 2, "q4": 1, "q4f": 1, "d": 2, "c": 1, "w": 3})),
    ("refresh", "POST", "/_refresh", None, None),
    ("delete 96", "DELETE", "/_doc/96", None, None),
    ("delete 12", "DELETE", "/_doc/12", None, None),
    ("refresh", "POST", "/_refresh", None, None),
    ("quiet past one retention lease sync", "SLEEP", None, 32, None),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
]
MAPPINGS["merge_quantized"] = MAPPINGS["quantized"]
# the first merge alone: the flat formats' weighted centroids reach disk
SCENARIOS["merge_quantized_clean"] = SCENARIOS["merge_quantized"][:7]
MAPPINGS["merge_quantized_clean"] = MAPPINGS["quantized"]

# bfloat16 dense_vector fields under every index type cz writes: the
# raw vectors in ES93BFloat16FlatVectorsFormat (16-bit values rounded to
# nearest even, aligned within a page), quantized from the full floats at
# flush and from the widened 16-bit values when merged; a field without
# index_options takes the default ones (int8_hnsw below 384 dimensions)
def _bfloat16_mapping():
    props = {}
    for name, field in MAPPINGS["quantized"]["properties"].items():
        if field.get("type") == "dense_vector":
            field = dict(field, element_type="bfloat16")
        elif "properties" in field:
            field = {"properties": {k: dict(v, element_type="bfloat16") for k, v in field["properties"].items()}}
        props[name] = field
    props["h"] = {"type": "dense_vector", "dims": 5, "similarity": "dot_product", "element_type": "bfloat16",
                  "index_options": {"type": "hnsw", "m": 6}}
    props["f"] = {"type": "dense_vector", "dims": 7, "similarity": "l2_norm", "element_type": "bfloat16",
                  "index_options": {"type": "flat"}}
    return {"properties": props}


def _bfloat16_bulk(start, n, every):
    """_quantized_bulk's documents, plus a dot_product field whose vectors
    are unit length within bfloat16's tolerance (0.02, not float's 1e-3)
    and a flat field."""
    lines = _quantized_bulk(start, n, every).splitlines()
    out = []
    for line in lines:
        doc = json.loads(line)
        if "n" in doc:
            i = doc["n"]
            v = [((i * 7 + k * 3) % 11) - 5.0 for k in range(5)]
            norm = sum(x * x for x in v) ** 0.5 or 1.0
            stretch = 1.0 + (i % 5) * 0.002  # squared magnitude up to ~1.016
            if i % 3 == 0:
                doc["h"] = [round(x / norm * stretch, 6) for x in v]
            if i % 2 == 0:
                doc["f"] = [round(((i * 13 + k * 5) % 17) * 0.37 - 3.1, 4) for k in range(7)]
        out.append(json.dumps(doc))
    return "\n".join(out) + "\n"


SCENARIOS["bfloat16"] = [
    (label, method, path, body, _bfloat16_bulk(*raw) if isinstance(raw, tuple) else raw)
    for label, method, path, body, raw in [
        ("index 0..39", "POST", "/_bulk", None,
         (0, 40, {"q8": 1, "q8l": 2, "q8m": 3, "q4": 1, "q4f": 5, "d": 1, "c": 1, "w": 4})),
        ("refresh", "POST", "/_refresh", None, None),
        ("index 40..69", "POST", "/_bulk", None,
         (40, 30, {"q8": 1, "q8l": 3, "q8m": 1, "q4": 2, "q4f": 1, "d": 1, "c": 1, "w": 1})),
        ("refresh", "POST", "/_refresh", None, None),
        ("index 70..89", "POST", "/_bulk", None,
         (70, 20, {"q8": 2, "q8l": 1, "q8m": 1, "q4": 1, "q4f": 3, "d": 1, "c": 4, "w": 2})),
        ("refresh", "POST", "/_refresh", None, None),
        ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
        ("index 90..109", "POST", "/_bulk", None,
         (90, 20, {"q8": 1, "q8l": 1, "q8m": 2, "q4": 1, "q4f": 1, "d": 2, "c": 1, "w": 3})),
        ("refresh", "POST", "/_refresh", None, None),
        ("delete 96", "DELETE", "/_doc/96", None, None),
        ("refresh", "POST", "/_refresh", None, None),
        ("flush", "POST", "/_flush", None, None),
    ]
]
MAPPINGS["bfloat16"] = _bfloat16_mapping()

# force merges: flush first (buffered documents become a segment), the
# merge policy's picks (TieredMergePolicy as Elasticsearch configures it),
# ShuffleForcedMergePolicy's order of the inputs (by name, oldest and newest
# interleaved), soft-deleted documents the retention leases still need kept
# as deleted documents of the merged segment while the _id postings keep
# live documents only, then the commit with force_merge_uuid and a refresh
SCENARIOS["merge"] = [
    ("index 1..4", "POST", "/_bulk", None, "".join(
        '{"index":{"_id":"%d"}}\n{"n":%d,"t":"v%d","s":"text %d"}\n' % (i, i, i % 3, i) for i in range(1, 5))),
    ("refresh", "POST", "/_refresh", None, None),
    ("overwrite 2", "PUT", "/_doc/2", {"n": 20, "t": "w", "x": 5}, None),
    ("delete 3", "DELETE", "/_doc/3", None, None),
    ("index 5", "PUT", "/_doc/5", {"n": 5, "s": "five words of text here"}, None),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 6,7", "POST", "/_bulk", None,
     '{"index":{"_id":"6"}}\n{"n":6,"t":"v0"}\n{"index":{"_id":"7"}}\n{"x":7}\n'),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("forcemerge 1 again", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("delete 6", "DELETE", "/_doc/6", None, None),
    ("forcemerge 1 (deletes)", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("index 8", "PUT", "/_doc/8", {"n": 8}, None),
    ("forcemerge (natural)", "POST", "/_forcemerge", None, None),
    ("forcemerge expunge", "POST", "/_forcemerge?only_expunge_deletes=true", None, None),
    ("forcemerge no flush", "POST", "/_forcemerge?max_num_segments=1&flush=false", None, None),
    ("flush", "POST", "/_flush", None, None),
]
# fields new to the index after a segment was written (`x`, `s`, then the
# soft-deletes field of the delete's tombstone): the overwrite of 1 brings
# the soft-deletes field to the first segment's doc-values update
# generation under that segment's next number, which `x` holds in the
# index; the merged segment numbers every field as the index does
SCENARIOS["merge_gen_fields"] = [
    ("index 1", "PUT", "/_doc/1", {"n": 1, "t": "a"}, None),
    ("flush", "POST", "/_flush", None, None),
    ("index 2,3, delete 9", "POST", "/_bulk", None,
     '{"index":{"_id":"2"}}\n{"x":1}\n{"index":{"_id":"3"}}\n{"s":"three"}\n{"delete":{"_id":"9"}}\n'),
    ("overwrite 1", "PUT", "/_doc/1", {"n": 10, "t": "b"}, None),
    ("delete 2", "DELETE", "/_doc/2", None, None),
    ("refresh", "POST", "/_refresh", None, None),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("flush", "POST", "/_flush", None, None),
]
# many segments: max_num_segments above one packs the smallest segments
# into merges (bin packing by size), merges cascade until the count fits
SCENARIOS["merge_tiers"] = [
    step for i in range(1, 8) for step in (
        ("index %d" % i, "POST", "/_bulk", None, "".join(
            '{"index":{"_id":"%d"}}\n{"n":%d,"t":"%s","s":"%s"}\n' % (i * 10 + j, j, "k" * j, "w " * (i + j))
            for j in range(i))),
        ("refresh", "POST", "/_refresh", None, None))
] + [
    ("forcemerge 3", "POST", "/_forcemerge?max_num_segments=3", None, None),
    ("forcemerge 2", "POST", "/_forcemerge?max_num_segments=2", None, None),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
]
# natural merges a reader open triggers: the ninth refresh's reader is
# opened over nine segments, then TieredMergePolicy merges them (into _9,
# not yet searchable); the tenth document lands in _a; overwrites and
# deletes leave soft deletes the merges of later refreshes keep (the
# primary's lease retains them); the flush commits the merged segment
SCENARIOS["merge_refresh"] = [
    step for i in range(1, 11) for step in (
        ("index %d" % i, "PUT", "/_doc/%d" % i, {"n": i, "t": "v%d" % (i % 4)}, None),
        ("refresh", "POST", "/_refresh", None, None))
] + [
    step for i in range(11, 20) for step in (
        ("overwrite %d" % (i - 10), "PUT", "/_doc/%d" % (i - 10), {"n": i}, None),
        ("refresh", "POST", "/_refresh", None, None))
] + [
    ("delete 1", "DELETE", "/_doc/1", None, None),
    ("refresh", "POST", "/_refresh", None, None),
    ("flush", "POST", "/_flush", None, None),
]
# a time-based index (an indexed @timestamp date): LogByteSizeMergePolicy
# merges 32 adjacent segments of one level at the 32nd refresh; deletes in
# adjacent segments are expunged run by run; forced merges take
# mergeFactor segments from the end, then the cheapest window down to the
# count, shuffled
SCENARIOS["merge_time"] = [
    step for i in range(1, 35) for step in (
        ("index %d" % i, "PUT", "/_doc/%d" % i,
         {"@timestamp": "2026-01-01T00:00:%02dZ" % (i % 60), "n": i, "s": "x" * (i * 37 % 200)}, None),
        ("refresh", "POST", "/_refresh", None, None))
] + [
    ("delete 33", "DELETE", "/_doc/33", None, None),
    ("overwrite 34", "PUT", "/_doc/34", {"@timestamp": "2026-01-02T00:00:00Z", "n": 0}, None),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 35", "PUT", "/_doc/35", {"@timestamp": "2026-01-03T00:00:00Z", "s": "y" * 500}, None),
    ("refresh", "POST", "/_refresh", None, None),
    ("forcemerge expunge", "POST", "/_forcemerge?only_expunge_deletes=true", None, None),
    ("index 36", "PUT", "/_doc/36", {"@timestamp": "2026-01-04T00:00:00Z", "s": "z"}, None),
    ("refresh", "POST", "/_refresh", None, None),
    ("forcemerge 2", "POST", "/_forcemerge?max_num_segments=2", None, None),
    # the 30s retention lease sync renews the peer-recovery lease at
    # whichever op each node's tick meets; one quiet interval lets both
    # renew it to the global checkpoint, so the last commit's
    # min_retained_seq_no (and what the merge prunes) is deterministic
    ("quiet past one retention lease sync", "SLEEP", None, 32, None),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
]
MAPPINGS["merge_time"] = {"properties": {"@timestamp": {"type": "date"}, "n": {"type": "long"}, "s": {"type": "keyword"}}}
# scenarios whose steps start background merges in Elasticsearch: each
# listing waits until the directory is stable
SETTLE = {"merge_refresh", "merge_time"}
# merged doc values, points and stored fields of the types scenario's
# fields, and of vectors (flat and HNSW without a graph)
SCENARIOS["merge_types"] = [s for s in SCENARIOS["types"] if s[1] != "POST" or "_flush" not in s[2]] + [
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
]
MAPPINGS["merge_types"] = MAPPINGS["types"]
SCENARIOS["merge_vectors"] = [
    ("index 0..39", "POST", "/_bulk", None, _vector_bulk(0, 40, {"v": 1, "u": 3, "l": 7, "b": 2, "bits": 5, "w": 4})),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 40..99", "POST", "/_bulk", None, _vector_bulk(40, 60, {"v": 2, "u": 1, "l": 1, "b": 1, "bits": 1, "w": 100})),
    ("refresh", "POST", "/_refresh", None, None),
    ("delete 41", "DELETE", "/_doc/41", None, None),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
]
MAPPINGS["merge_vectors"] = {"properties": dict(MAPPINGS["vectors"]["properties"], **{
    "b": {"type": "dense_vector", "dims": 4, "element_type": "byte", "similarity": "dot_product"},
    "u": {"type": "dense_vector", "dims": 3, "similarity": "cosine", "index_options": {"type": "hnsw", "m": 8}},
})}

# closing and reopening: the close verification force-flushes, the closed
# copy (NoOpEngine) opens its translog once (a new generation), reopening
# recovers and trims it; the primary term and the shard and index state
# files move with each reassignment. These scenarios also compare the
# translog, shard _state and index _state listings after each step.
CLOSE_STEPS = [
    ("index 1,2", "POST", "/_bulk", None, BULK),
    ("refresh", "POST", "/_refresh", None, None),
    ("close", "POST", "/_close", None, None),
    ("get 1 (closed)", "GET", "/_doc/1", None, None),
    ("close again", "POST", "/_close", None, None),
    ("open", "POST", "/_open", None, None),
    ("open again", "POST", "/_open", None, None),
    ("overwrite 1", "PUT", "/_doc/1", {"n": 3}, None),
    ("close", "POST", "/_close", None, None),
    ("open", "POST", "/_open", None, None),
    ("get 1", "GET", "/_doc/1", None, None),
]
# nested objects: each document is a block (nested documents, then the
# root) added, soft-updated and soft-deleted whole; SegmentInfo.hasBlocks
# is set by a block of more than one document and carried through merges
MAPPINGS["nested"] = {"properties": {
    "n": {"type": "long"},
    "t": {"type": "keyword"},
    "p": {"type": "nested", "properties": {"k": {"type": "keyword"}, "v": {"type": "long"}}},
}}
SCENARIOS["nested"] = [
    ("index 1 (2 nested), 2 (none)", "POST", "/_bulk", None,
     '{"index":{"_id":"1"}}\n{"n":1,"p":[{"k":"a","v":1},{"k":"b","v":2}]}\n'
     '{"index":{"_id":"2"}}\n{"n":2,"t":"x"}\n'),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 3 (no nested) alone", "PUT", "/_doc/3", {"n": 3}, None),
    ("refresh", "POST", "/_refresh", None, None),
    ("overwrite 1 (3 nested)", "PUT", "/_doc/1", {"n": 10, "p": [{"k": "c"}, {"k": "d"}, {"v": 5}]}, None),
    ("overwrite 2 (1 nested)", "PUT", "/_doc/2", {"n": 20, "p": {"k": "e", "v": 7}}, None),
    ("delete 1", "DELETE", "/_doc/1", None, None),
    ("refresh", "POST", "/_refresh", None, None),
    ("flush", "POST", "/_flush", None, None),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("flush", "POST", "/_flush", None, None),
]
# index sorting: each flush sorts its segment (IndexingChain.maybeSortSegment,
# written in the sorted creation order of the codec's files) and a merge of
# sorted segments interleaves them (MultiSorter) or, when they do not
# overlap, appends them; the sort is recorded in each SegmentInfo
MAPPINGS["sort"] = {"properties": {
    "rank": {"type": "integer"}, "t": {"type": "keyword"}, "s": {"type": "text"},
    "d": {"type": "date"}, "f": {"type": "float"}, "b": {"type": "boolean"},
}}
SETTINGS["sort"] = {"index.sort.field": ["rank", "t"], "index.sort.order": ["asc", "desc"]}
SCENARIOS["sort"] = [
    ("index 1..4 (ranks 4 1 3 2)", "POST", "/_bulk", None,
     '{"index":{"_id":"1"}}\n{"rank":4,"t":"d","s":"four","f":4.5}\n'
     '{"index":{"_id":"2"}}\n{"rank":1,"t":["b","a"],"s":"one","d":"2020-01-01"}\n'
     '{"index":{"_id":"3"}}\n{"rank":3,"t":"c","b":true}\n'
     '{"index":{"_id":"4"}}\n{"rank":2,"t":"x","s":"two words"}\n'),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 5..8 (ranks 0 6 - [7,2])", "POST", "/_bulk", None,
     '{"index":{"_id":"5"}}\n{"rank":0,"t":"e"}\n'
     '{"index":{"_id":"6"}}\n{"rank":6,"s":"six"}\n'
     '{"index":{"_id":"7"}}\n{"t":"m","f":-1}\n'
     '{"index":{"_id":"8"}}\n{"rank":[7,2],"t":"z"}\n'),
    ("overwrite 8 (rank 3)", "PUT", "/_doc/8", {"rank": 3, "t": "c"}, None),
    ("delete 3", "DELETE", "/_doc/3", None, None),
    ("index 9 (rank 2, tie)", "PUT", "/_doc/9", {"rank": 2, "t": "y"}, None),
    ("refresh", "POST", "/_refresh", None, None),
    ("flush", "POST", "/_flush", None, None),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("flush", "POST", "/_flush", None, None),
]
MAPPINGS["sort_append"] = MAPPINGS["sort"]
SETTINGS["sort_append"] = {"index.sort.field": "rank"}
SCENARIOS["sort_append"] = [
    ("index 1..3 (ranks 3 1 2)", "POST", "/_bulk", None, "".join(
        '{"index":{"_id":"%d"}}\n{"rank":%d}\n' % (i, r) for i, r in ((1, 3), (2, 1), (3, 2)))),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 4..6 (ranks 6 4 5)", "POST", "/_bulk", None, "".join(
        '{"index":{"_id":"%d"}}\n{"rank":%d,"t":"v"}\n' % (i, r) for i, r in ((4, 6), (5, 4), (6, 5)))),
    ("refresh", "POST", "/_refresh", None, None),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("flush", "POST", "/_flush", None, None),
]
MAPPINGS["sort_kw"] = MAPPINGS["sort"]
SETTINGS["sort_kw"] = {"index.sort.field": ["t", "f", "d"], "index.sort.order": ["desc", "asc", "desc"],
                       "index.sort.missing": ["_first", "_last", "_first"], "index.sort.mode": ["max", "min", "max"]}
SCENARIOS["sort_kw"] = [
    ("index 1..5", "POST", "/_bulk", None,
     '{"index":{"_id":"1"}}\n{"t":["a","q"],"f":2}\n'
     '{"index":{"_id":"2"}}\n{"f":1.5,"d":"2021-05-05"}\n'
     '{"index":{"_id":"3"}}\n{"t":"q","f":[3,-2]}\n'
     '{"index":{"_id":"4"}}\n{"t":"b","d":["2020-01-01","2022-01-01"]}\n'
     '{"index":{"_id":"5"}}\n{"t":"q"}\n'),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 6,7", "POST", "/_bulk", None,
     '{"index":{"_id":"6"}}\n{"t":"r","f":0}\n{"index":{"_id":"7"}}\n{"d":"2019-01-01"}\n'),
    ("refresh", "POST", "/_refresh", None, None),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("flush", "POST", "/_flush", None, None),
]
MAPPINGS["sort_nested"] = MAPPINGS["nested"]
SETTINGS["sort_nested"] = {"index.sort.field": "n", "index.sort.order": "desc"}
SCENARIOS["sort_nested"] = [
    ("index 1 (2 nested), 2 (none), 3 (1 nested)", "POST", "/_bulk", None,
     '{"index":{"_id":"1"}}\n{"n":1,"p":[{"k":"a","v":1},{"k":"b","v":2}]}\n'
     '{"index":{"_id":"2"}}\n{"n":5,"t":"x"}\n'
     '{"index":{"_id":"3"}}\n{"n":3,"p":{"k":"c"}}\n'),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 4 (no n, 1 nested)", "PUT", "/_doc/4", {"t": "y", "p": [{"v": 9}]}, None),
    ("overwrite 1 (3 nested)", "PUT", "/_doc/1", {"n": 4, "p": [{"k": "c"}, {"k": "d"}, {"v": 5}]}, None),
    ("index 5 (n 2)", "PUT", "/_doc/5", {"n": 2}, None),
    ("refresh", "POST", "/_refresh", None, None),
    ("delete 3", "DELETE", "/_doc/3", None, None),
    ("flush", "POST", "/_flush", None, None),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("flush", "POST", "/_flush", None, None),
]
# the best_compression codec: Zstd814 BEST_COMPRESSION stored fields (ZSTD
# level 3, 240 KiB chunks of at most 2048 documents; a chunk of twice that
# is sliced), the .si recording both stored-fields modes; a merge copies
# the chunks of a reader without deletions and re-buffers the others
MAPPINGS["zstd"] = {"properties": dict(MAPPING["properties"], blob={"type": "object", "enabled": False})}
SETTINGS["zstd"] = {"index.codec": "best_compression"}
SCENARIOS["zstd"] = [
    ("index 0..2999", "POST", "/_bulk", None, "".join(
        '{"index":{"_id":"%d"}}\n{"n":%d,"t":"v%d","s":"text number %d of the zstd scenario"}\n' % (i, i, i % 13, i)
        for i in range(3000))),
    ("refresh", "POST", "/_refresh", None, None),
    ("index big (sliced chunk)", "PUT", "/_doc/big", {"blob": {"x": "abcdefghij%d " * 50000 % tuple(range(50000))}}, None),
    ("overwrite 5", "PUT", "/_doc/5", {"n": 55, "t": "w"}, None),
    ("delete 7", "DELETE", "/_doc/7", None, None),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 3000..3009", "POST", "/_bulk", None, "".join(
        '{"index":{"_id":"%d"}}\n{"n":%d}\n' % (i, i) for i in range(3000, 3010))),
    ("flush", "POST", "/_flush", None, None),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("flush", "POST", "/_flush", None, None),
]
MAPPINGS["zstd_flush"] = MAPPINGS["zstd"]
SETTINGS["zstd_flush"] = SETTINGS["zstd"]
SCENARIOS["zstd_flush"] = SCENARIOS["zstd"][:8]
SCENARIOS["close"] = CLOSE_STEPS
# the time series doc-values format on a standard index
# (index.use_time_series_doc_values_format): the fields
# PerFieldFormatSupplier routes there (user fields and _seq_no) go to
# ES8193TSDB_0, the other meta fields stay on Lucene90_0; numeric blocks of
# 128 values (512 with the large block size), sparse and multi-valued
# columns, constant and low-cardinality ones, then a merge of both formats
MAPPINGS["tsdb_dv"] = {"properties": {
    "n": {"type": "long"}, "t": {"type": "keyword"}, "d": {"type": "date"}, "f": {"type": "double"},
    "b": {"type": "boolean"}, "ip": {"type": "ip"}, "c": {"type": "keyword"}, "s": {"type": "text"},
    "g": {"type": "keyword"},
}}
SETTINGS["tsdb_dv"] = {"index.use_time_series_doc_values_format": True}


def _tsdb_doc(i):
    doc = {"d": 1700000000000 + i * 1000, "c": "const", "g": "g%d" % (i // 650)}
    if i % 3:
        doc["n"] = (i * 7919) % 1000 - 300
    if i % 5 == 0:
        doc["n"] = [i, -i, i * 1000003]
    doc["t"] = ["alpha", "beta", "gamma", "delta"][i % 4] if i % 7 else ["x%d" % i, "alpha"]
    if i % 2:
        doc["f"] = i / 8.0
    if i % 11 == 0:
        doc["b"] = [True, False] if i % 22 else True
    if i % 4 == 1:
        doc["ip"] = "10.0.%d.%d" % (i // 256, i % 256)
    if i % 9 == 0:
        doc["s"] = "words %d" % i
    return doc


def _tsdb_bulk(start, n):
    return "".join('{"index":{"_id":"%d"}}\n%s\n' % (i, json.dumps(_tsdb_doc(i))) for i in range(start, start + n))


SCENARIOS["tsdb_dv"] = [
    ("index 0..299", "POST", "/_bulk", None, _tsdb_bulk(0, 300)),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 300..309", "POST", "/_bulk", None, _tsdb_bulk(300, 10)),
    ("overwrite 4", "PUT", "/_doc/4", {"n": 44, "t": "zeta"}, None),
    ("delete 6", "DELETE", "/_doc/6", None, None),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 310 (one field)", "PUT", "/_doc/310", {"c": "const"}, None),
    ("flush", "POST", "/_flush", None, None),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("flush", "POST", "/_flush", None, None),
]
# the same writes without the merge: the flushed segments (both formats,
# a gen'd soft-deletes update beside them) are compared byte for byte
MAPPINGS["tsdb_dv_flush"] = MAPPINGS["tsdb_dv"]
SETTINGS["tsdb_dv_flush"] = SETTINGS["tsdb_dv"]
SCENARIOS["tsdb_dv_flush"] = SCENARIOS["tsdb_dv"][:8]
MAPPINGS["tsdb_dv_large"] = MAPPINGS["tsdb_dv"]
SETTINGS["tsdb_dv_large"] = {"index.use_time_series_doc_values_format": True,
                             "index.use_time_series_doc_values_format_large_block_size": True}
# a sorted index: the primary sort field (ascending, single-valued) may
# take the ordinal-range layout, and a merge of sorted segments without
# deletions goes through the format's optimized merge
MAPPINGS["tsdb_dv_sort"] = MAPPINGS["tsdb_dv"]
SETTINGS["tsdb_dv_sort"] = {"index.use_time_series_doc_values_format": True, "index.sort.field": ["g", "d"]}
SCENARIOS["tsdb_dv_sort"] = [
    ("index 0..599", "POST", "/_bulk", None, _tsdb_bulk(0, 600)),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 600..1299", "POST", "/_bulk", None, _tsdb_bulk(600, 700)),
    ("refresh", "POST", "/_refresh", None, None),
    ("flush", "POST", "/_flush", None, None),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("flush", "POST", "/_flush", None, None),
]
MAPPINGS["tsdb_dv_sort_flush"] = MAPPINGS["tsdb_dv"]
SETTINGS["tsdb_dv_sort_flush"] = SETTINGS["tsdb_dv_sort"]
SCENARIOS["tsdb_dv_sort_flush"] = SCENARIOS["tsdb_dv_sort"][:5]
SCENARIOS["tsdb_dv_large"] = [
    ("index 0..1099", "POST", "/_bulk", None, _tsdb_bulk(0, 1100)),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 1100..1109", "POST", "/_bulk", None, _tsdb_bulk(1100, 10)),
    ("flush", "POST", "/_flush", None, None),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("flush", "POST", "/_flush", None, None),
]
# binary doc values under the time series doc-values format: ZSTD level-1
# blocks closed at 512 KiB or 8096 docs (128 KiB / 1024 docs without the
# large binary block size), a value above the byte threshold alone in its
# block, sparse docs, then a merge (and, sorted, the optimized merge)
MAPPINGS["tsdb_bin"] = {"properties": dict(MAPPINGS["tsdb_dv"]["properties"],
                                           bin={"type": "binary", "doc_values": True},
                                           v={"type": "dense_vector", "dims": 3, "index": False})}
SETTINGS["tsdb_bin"] = SETTINGS["tsdb_dv"]


def _tsdb_bin_doc(i):
    doc = _tsdb_doc(i)
    if i % 4 != 3:
        raw = bytes(((i * 31 + k * (i % 7 + 1)) & 0xFF) for k in range(i % 53))
        doc["bin"] = base64.b64encode(raw).decode()
    if i % 6 == 0:
        doc["v"] = [i / 3.0, -1.5, (i % 17) * 0.25]
    return doc


def _tsdb_bin_bulk(start, n):
    return "".join('{"index":{"_id":"%d"}}\n%s\n' % (i, json.dumps(_tsdb_bin_doc(i))) for i in range(start, start + n))


_BIG_BIN = base64.b64encode(bytes(((k * 7 + (k >> 9)) & 0xFF) for k in range(600 * 1024))).decode()
SCENARIOS["tsdb_bin"] = [
    ("index 0..2999", "POST", "/_bulk", None, _tsdb_bin_bulk(0, 3000)),
    ("index 3000..5999", "POST", "/_bulk", None, _tsdb_bin_bulk(3000, 3000)),
    ("index 6000..8999", "POST", "/_bulk", None, _tsdb_bin_bulk(6000, 3000)),
    ("index big", "PUT", "/_doc/big", {"bin": _BIG_BIN, "c": "big"}, None),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 9000..9099", "POST", "/_bulk", None, _tsdb_bin_bulk(9000, 100)),
    ("overwrite 4", "PUT", "/_doc/4", {"bin": "AAEC", "t": "zeta"}, None),
    ("delete 6", "DELETE", "/_doc/6", None, None),
    ("refresh", "POST", "/_refresh", None, None),
    ("flush", "POST", "/_flush", None, None),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("flush", "POST", "/_flush", None, None),
]
MAPPINGS["tsdb_bin_flush"] = MAPPINGS["tsdb_bin"]
SETTINGS["tsdb_bin_flush"] = SETTINGS["tsdb_bin"]
SCENARIOS["tsdb_bin_flush"] = SCENARIOS["tsdb_bin"][:10]
MAPPINGS["tsdb_bin_small"] = MAPPINGS["tsdb_bin"]
SETTINGS["tsdb_bin_small"] = {"index.use_time_series_doc_values_format": True,
                              "index.use_time_series_doc_values_format_large_binary_block_size": False}
SCENARIOS["tsdb_bin_small"] = SCENARIOS["tsdb_bin"]
# (without the vector field: dense_vector beside an index sort is refused)
MAPPINGS["tsdb_bin_sort"] = {"properties": {k: v for k, v in MAPPINGS["tsdb_bin"]["properties"].items() if k != "v"}}
SETTINGS["tsdb_bin_sort"] = SETTINGS["tsdb_dv_sort"]
SCENARIOS["tsdb_bin_sort"] = [
    ("index 0..4999", "POST", "/_bulk", None, _tsdb_bin_bulk(0, 5000)),
    ("index big", "PUT", "/_doc/big", {"bin": _BIG_BIN, "g": "g3", "d": 1700000000000}, None),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 5000..9199", "POST", "/_bulk", None, _tsdb_bin_bulk(5000, 4200)),
    ("refresh", "POST", "/_refresh", None, None),
    ("flush", "POST", "/_flush", None, None),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("flush", "POST", "/_flush", None, None),
]
# doc-values skip indexes (index.mapping.use_doc_values_skipper): every
# field with doc values that is not indexed gets a RANGE skip index in
# .dvs: 4096-doc intervals, extended over dense constant runs, in levels
# of 8 (40000 docs reach the second level); sparse, multi-valued and
# indexed (skipper-less) fields beside them; then the same on the time
# series doc-values format
MAPPINGS["skipper"] = {"properties": {
    "k": {"type": "keyword", "index": False}, "n": {"type": "long", "index": False},
    "d": {"type": "date", "index": False}, "f": {"type": "double", "index": False},
    "b": {"type": "boolean", "index": False}, "ip": {"type": "ip", "index": False},
    "c": {"type": "keyword", "index": False}, "m": {"type": "long", "index": False},
    "t": {"type": "keyword", "index": False}, "s": {"type": "keyword"}, "x": {"type": "long"},
}}
SETTINGS["skipper"] = {"index.mapping.use_doc_values_skipper": True}


def _skip_doc(i):
    doc = {"k": "k%d" % (i % 97), "n": (i * 7919) % 100000 - 5000, "d": 1700000000000 + i * 1000,
           "f": i / 3.0, "b": i % 3 == 0, "ip": "10.%d.%d.%d" % (i >> 16, (i >> 8) & 255, i & 255),
           "c": "same", "m": [i, i * 2] if i % 5 == 0 else i, "s": "s%d" % (i % 10), "x": i}
    if i % 7 == 0:
        doc["t"] = "t%d" % (i % 3)
    return doc


def _skip_bulk(start, n):
    return "".join('{"index":{"_id":"%d"}}\n%s\n' % (i, json.dumps(_skip_doc(i))) for i in range(start, start + n))


SCENARIOS["skipper"] = [
    ("index 0..9999", "POST", "/_bulk", None, _skip_bulk(0, 10000)),
    ("index 10000..19999", "POST", "/_bulk", None, _skip_bulk(10000, 10000)),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 20000..29999", "POST", "/_bulk", None, _skip_bulk(20000, 10000)),
    ("index 30000..39999", "POST", "/_bulk", None, _skip_bulk(30000, 10000)),
    ("refresh", "POST", "/_refresh", None, None),
    ("overwrite 4", "PUT", "/_doc/4", {"k": "z", "n": 1, "c": "other"}, None),
    ("delete 6", "DELETE", "/_doc/6", None, None),
    ("refresh", "POST", "/_refresh", None, None),
    ("flush", "POST", "/_flush", None, None),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("flush", "POST", "/_flush", None, None),
]
MAPPINGS["skipper_flush"] = MAPPINGS["skipper"]
SETTINGS["skipper_flush"] = SETTINGS["skipper"]
SCENARIOS["skipper_flush"] = SCENARIOS["skipper"][:10]
MAPPINGS["skipper_tsdb"] = MAPPINGS["skipper"]
SETTINGS["skipper_tsdb"] = {"index.mapping.use_doc_values_skipper": True,
                            "index.use_time_series_doc_values_format": True}
SCENARIOS["skipper_tsdb"] = SCENARIOS["skipper"]
# a time_series index: documents routed and named by their dimensions
# (synthetic _id, _tsid, _ts_routing_hash), sorted by _tsid then
# @timestamp descending, doc-values skippers in place of points and terms
# for the dimensions and @timestamp, the ES94 bloom filter of the
# synthetic _id; the source stored (an Elasticsearch node without an
# enterprise license stores it: DIVERGENCES D-0033)
MAPPINGS["tsdb_docs"] = {"properties": {
    "@timestamp": {"type": "date"}, "host": {"type": "keyword", "time_series_dimension": True},
    "n": {"type": "integer", "time_series_dimension": True}, "cpu": {"type": "double", "time_series_metric": "gauge"},
    "req": {"type": "long", "time_series_metric": "counter"}, "tag": {"type": "keyword"},
}}
SETTINGS["tsdb_docs"] = {"index.mode": "time_series", "index.routing_path": ["host", "n"],
                         "index.time_series.start_time": "2021-04-28T00:00:00Z",
                         "index.time_series.end_time": "2021-04-29T00:00:00Z",
                         "index.mapping.source.mode": "stored"}


def _ts_doc(i):
    doc = {"@timestamp": 1619568000000 + i * 61000 + (i % 7), "host": "h%d" % (i % 13), "n": i % 4,
           "cpu": (i % 17) / 8.0, "req": i * 31}
    if i % 3:
        doc["tag"] = ["a", "b", "c"][i % 3]
    return doc


def _ts_bulk(start, n):
    return "".join('{"create":{}}\n%s\n' % json.dumps(_ts_doc(i)) for i in range(start, start + n))


def _ts_delete(step, item):
    # the synthetic _id the node gave a document of an earlier bulk
    return lambda replies: "/_doc/" + json.loads(replies[step])["items"][item]["create"]["_id"]


SCENARIOS["tsdb_docs"] = [
    ("create 0..299", "POST", "/_bulk", None, _ts_bulk(0, 300)),
    ("refresh", "POST", "/_refresh", None, None),
    ("create 300..309", "POST", "/_bulk", None, _ts_bulk(300, 10)),
    ("delete 7 (flushed)", "DELETE", _ts_delete(0, 7), None, None),
    ("delete 303 (buffered)", "DELETE", _ts_delete(2, 3), None, None),
    ("index 5 again", "POST", "/_bulk", None, '{"index":{}}\n%s\n' % json.dumps(_ts_doc(5))),
    ("refresh", "POST", "/_refresh", None, None),
    ("flush", "POST", "/_flush", None, None),
]
# then merged into one segment: the documents in _tsid and @timestamp
# order, the bloom filters of the synthetic _id folded into one
# (ES94BloomFilterDocValuesFormat's optimized merge)
MAPPINGS["tsdb_docs_merge"] = MAPPINGS["tsdb_docs"]
SETTINGS["tsdb_docs_merge"] = SETTINGS["tsdb_docs"]
SCENARIOS["tsdb_docs_merge"] = SCENARIOS["tsdb_docs"] + [
    ("create 310..1709", "POST", "/_bulk", None, _ts_bulk(310, 1400)),
    ("refresh", "POST", "/_refresh", None, None),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("flush", "POST", "/_flush", None, None),
]
# the same on two shards: each document goes where its dimensions route it
MAPPINGS["tsdb_docs2"] = MAPPINGS["tsdb_docs"]
SETTINGS["tsdb_docs2"] = SETTINGS["tsdb_docs"]
SCENARIOS["tsdb_docs2"] = SCENARIOS["tsdb_docs"]
SHARDS["tsdb_docs2"] = 2
SCENARIOS["close2"] = CLOSE_STEPS
SHARDS["close2"] = 2
# the translog settings: a small generation threshold rolls the translog
# after a write (IndexShard.afterWriteOperation, on the flush thread pool in
# Elasticsearch, hence the pauses), a small flush threshold commits; async
# durability syncs on its interval instead of before each response, and the
# close verification syncs what is left
TL_DOC = {"n": 3, "t": "c", "s": "words " * 20}
SETTINGS["translog_roll"] = {"index.translog.generation_threshold_size": "200b"}
SCENARIOS["translog_roll"] = [
    ("index 1,2", "POST", "/_bulk", None, BULK),
    ("pause", "SLEEP", "", 1, None),
    ("index 3", "PUT", "/_doc/3", TL_DOC, None),
    ("pause", "SLEEP", "", 1, None),
    ("index 4", "PUT", "/_doc/4", dict(TL_DOC, n=4), None),
    ("pause", "SLEEP", "", 1, None),
    ("flush", "POST", "/_flush", None, None),
    ("index 5", "PUT", "/_doc/5", dict(TL_DOC, n=5), None),
    ("pause", "SLEEP", "", 1, None),
    ("update threshold", "PUT", "/_settings", {"index.translog.generation_threshold_size": "64mb"}, None),
    ("index 6", "PUT", "/_doc/6", dict(TL_DOC, n=6), None),
    ("pause", "SLEEP", "", 1, None),
    ("refresh", "POST", "/_refresh", None, None),
]
SETTINGS["translog_flush"] = {"index.translog.flush_threshold_size": "400b"}
SCENARIOS["translog_flush"] = [
    ("index 1,2", "POST", "/_bulk", None, BULK),
    ("pause", "SLEEP", "", 1, None),
    ("index 3", "PUT", "/_doc/3", TL_DOC, None),
    ("pause", "SLEEP", "", 1, None),
    ("index 4", "PUT", "/_doc/4", dict(TL_DOC, n=4), None),
    ("pause", "SLEEP", "", 1, None),
    ("delete 1", "DELETE", "/_doc/1", None, None),
    ("pause", "SLEEP", "", 1, None),
    ("index 5", "PUT", "/_doc/5", dict(TL_DOC, n=5), None),
    ("pause", "SLEEP", "", 1, None),
    ("refresh", "POST", "/_refresh", None, None),
]
SETTINGS["translog_async"] = {"index.translog.durability": "async", "index.translog.sync_interval": "200ms"}
SCENARIOS["translog_async"] = [
    ("index 1,2", "POST", "/_bulk", None, BULK),
    ("pause", "SLEEP", "", 1, None),
    ("overwrite 1", "PUT", "/_doc/1", {"n": 10, "t": "a2"}, None),
    ("delete 2", "DELETE", "/_doc/2", None, None),
    ("pause", "SLEEP", "", 1, None),
    ("flush", "POST", "/_flush", None, None),
    ("index 3", "PUT", "/_doc/3", TL_DOC, None),
    ("request durability", "PUT", "/_settings", {"index.translog.durability": "request"}, None),
    ("index 4", "PUT", "/_doc/4", dict(TL_DOC, n=4), None),
    ("async durability", "PUT", "/_settings", {"index.translog.durability": "async"}, None),
    ("index 5", "PUT", "/_doc/5", dict(TL_DOC, n=5), None),
    ("close", "POST", "/_close", None, None),
    ("open", "POST", "/_open", None, None),
    ("get 5", "GET", "/_doc/5", None, None),
]
FULL_LAYOUT = {"close", "close2", "translog_roll", "translog_flush", "translog_async"}
SETTLE |= {"close", "close2", "translog_roll", "translog_flush", "translog_async"}
# the legacy postings format (ES812Postings) in a standard index: the
# `_id` bloom filter's delegate too; terms over more than eight blocks of
# documents (two skip levels) and a block of positions, dictionaries of
# several blocks, then merges
MAPPINGS["es812"] = {"properties": {"body": {"type": "text"}, "tag": {"type": "keyword"},
                                    "few": {"type": "text", "index_options": "freqs"},
                                    "ids": {"type": "keyword", "index_options": "docs"}, "n": {"type": "long"}}}
SETTINGS["es812"] = {"index.use_legacy_postings_format": True}
_ES812_WORDS = ["alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta", "iota", "kappa"]


def _es812_doc(i):
    body = " ".join("common" if k % 4 == 0 else _ES812_WORDS[(i + k * 3) % 10] for k in range(1 + (i * 7) % 13))
    if i % 11 == 0:
        body += " rare%d" % i
    return {"body": body, "tag": "t%05d" % ((i * 7919) % 10007), "few": "x%d y" % (i % 3), "ids": "u%d" % (i // 2), "n": i}


def _es812_bulk(start, n):
    return "".join('{"index":{"_id":"%d"}}\n%s\n' % (i, json.dumps(_es812_doc(i))) for i in range(start, start + n))


SCENARIOS["es812"] = [
    ("index 0..1499", "POST", "/_bulk", None, _es812_bulk(0, 1500)),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 1500..1799", "POST", "/_bulk", None, _es812_bulk(1500, 300)),
    ("overwrite 3", "PUT", "/_doc/3", {"body": "common common common words", "tag": "t3"}, None),
    ("delete 4", "DELETE", "/_doc/4", None, None),
    ("refresh", "POST", "/_refresh", None, None),
    ("flush", "POST", "/_flush", None, None),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("flush", "POST", "/_flush", None, None),
]
SCENARIOS["es812_flush"] = SCENARIOS["es812"][:7]
MAPPINGS["es812_flush"] = MAPPINGS["es812"]
SETTINGS["es812_flush"] = SETTINGS["es812"]
# a time_series index's text field: ES812Postings is the default postings
# format of the mode (index.use_legacy_postings_format)
MAPPINGS["tsdb_text"] = {"properties": dict(MAPPINGS["tsdb_docs"]["properties"], msg={"type": "text"})}
SETTINGS["tsdb_text"] = SETTINGS["tsdb_docs"]


def _ts_text_bulk(start, n):
    return "".join('{"create":{}}\n%s\n' % json.dumps(dict(_ts_doc(i), msg="request %d from h%d took %d ms" % (i, i % 13, i % 50)))
                   for i in range(start, start + n))


SCENARIOS["tsdb_text"] = [
    ("create 0..299", "POST", "/_bulk", None, _ts_text_bulk(0, 300)),
    ("refresh", "POST", "/_refresh", None, None),
    ("create 300..309", "POST", "/_bulk", None, _ts_text_bulk(300, 10)),
    ("refresh", "POST", "/_refresh", None, None),
    ("flush", "POST", "/_flush", None, None),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("flush", "POST", "/_flush", None, None),
]
# a logsdb index, its source kept as sent (a basic-licensed node keeps it
# so anyway: D-0033): best_compression stored fields, ES812Postings, the
# ES819 doc values, @timestamp sorted descending into doc values with a
# skip index, _seq_no in doc values only, malformed values ignored
MAPPINGS["logsdb"] = {"properties": {
    "host": {"properties": {"name": {"type": "keyword"}}}, "message": {"type": "text"},
    "n": {"type": "long"}, "level": {"type": "keyword"}, "ip": {"type": "ip"}, "ok": {"type": "boolean"},
}}
SETTINGS["logsdb"] = {"index.mode": "logsdb", "index.mapping.source.mode": "stored"}


def _logs_doc(i):
    doc = {"@timestamp": 1704067200000 + ((i * 7919) % 1000) * 61000 + (i % 7), "host": {"name": "h%d" % (i % 13)},
           "message": "request %d from h%d took %d ms" % (i, i % 13, i % 50), "n": i * 31}
    if i % 3:
        doc["level"] = ["info", "warn", "error"][i % 3]
    if i % 5 == 0:
        doc["ip"] = "10.0.%d.%d" % (i % 256, (i * 7) % 256)
    if i % 11 == 0:
        doc["n"] = "not a number"
    if i % 4 == 0:
        doc["ok"] = bool(i % 8)
    return doc


def _logs_bulk(start, n):
    return "".join('{"index":{"_id":"%d"}}\n%s\n' % (i, json.dumps(_logs_doc(i))) for i in range(start, start + n))


SCENARIOS["logsdb"] = [
    ("index 0..299", "POST", "/_bulk", None, _logs_bulk(0, 300)),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 300..309", "POST", "/_bulk", None, _logs_bulk(300, 10)),
    ("overwrite 3", "PUT", "/_doc/3", _logs_doc(1003), None),
    ("delete 4", "DELETE", "/_doc/4", None, None),
    ("refresh", "POST", "/_refresh", None, None),
    ("flush", "POST", "/_flush", None, None),
]
MAPPINGS["logsdb_merge"] = MAPPINGS["logsdb"]
SETTINGS["logsdb_merge"] = SETTINGS["logsdb"]
SCENARIOS["logsdb_merge"] = SCENARIOS["logsdb"] + [
    ("index 310..1709", "POST", "/_bulk", None, _logs_bulk(310, 1400)),
    ("refresh", "POST", "/_refresh", None, None),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("flush", "POST", "/_flush", None, None),
]


# term vectors (Lucene90TermVectorsFormat): every term_vector value of a
# text field, multi-valued fields (positions and offsets across the gaps),
# repeated and empty values, a multi-field, a field storing them first met
# after some documents (the writer fills those in empty), chunks cut at 128
# documents and at 4 KiB of term bytes; merges copy the chunks of a reader
# without deletions and add the others' documents again
_TV_WORDS = ["alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta", "iota", "kappa", "lambda", "mu"]


def _tv_doc(i):
    words = [_TV_WORDS[(i * 7 + k * 3) % len(_TV_WORDS)] for k in range(i % 5 + 1)]
    doc = {"plain": " ".join(words), "kw": "k%d" % (i % 4)}
    if i % 3 != 0:
        doc["y"] = " ".join(words + words[:1])
        doc["po"] = [" ".join(words), "Second value %d %s" % (i, words[0])]
    if i % 4 != 1:
        doc["p"] = " ".join(reversed(words))
        doc["o"] = "%s, %s! %s" % (words[0], words[-1], words[0])
        doc["pp"] = words[-1]
        doc["all"] = ["", " ".join(words), "the end"]
    if i >= 5:
        doc["late"] = "late %d %s" % (i, " ".join(words))
        doc["m"] = "Multi Field %s" % words[0]
    return doc


def _tv_bulk(start, n):
    return "".join('{"index":{"_id":"%d"}}\n%s\n' % (i, json.dumps(_tv_doc(i))) for i in range(start, start + n))


MAPPINGS["term_vectors"] = {"properties": {
    "plain": {"type": "text"},
    "kw": {"type": "keyword"},
    "y": {"type": "text", "term_vector": "yes"},
    "p": {"type": "text", "term_vector": "with_positions"},
    "o": {"type": "text", "term_vector": "with_offsets"},
    "po": {"type": "text", "term_vector": "with_positions_offsets", "position_increment_gap": 10},
    "pp": {"type": "text", "term_vector": "with_positions_payloads"},
    "all": {"type": "text", "term_vector": "with_positions_offsets_payloads", "analyzer": "whitespace"},
    "late": {"type": "text", "term_vector": "with_positions_offsets", "store": True},
    "m": {"type": "text", "fields": {"tv": {"type": "text", "term_vector": "with_positions_offsets", "analyzer": "simple"}}},
}}
SCENARIOS["term_vectors"] = [
    ("index 0..2 (no vectors yet)", "POST", "/_bulk", None,
     '{"index":{"_id":"0"}}\n{"plain":"no vectors","kw":"a"}\n'
     '{"index":{"_id":"1"}}\n{"kw":"b"}\n'
     '{"index":{"_id":"2"}}\n{"plain":"still none"}\n'),
    ("index 3..9", "POST", "/_bulk", None, _tv_bulk(3, 7)),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 10..299", "POST", "/_bulk", None, _tv_bulk(10, 290)),
    ("index 300 (5 KiB of terms)", "PUT", "/_doc/300",
     {"po": " ".join("w%04d" % k for k in range(900)), "y": "big"}, None),
    ("index 301..310", "POST", "/_bulk", None, _tv_bulk(301, 10)),
    ("flush", "POST", "/_flush", None, None),
]
MAPPINGS["merge_term_vectors"] = MAPPINGS["term_vectors"]
SCENARIOS["merge_term_vectors"] = [
    ("index 0..2 (no vectors)", "POST", "/_bulk", None,
     '{"index":{"_id":"0"}}\n{"plain":"no vectors","kw":"a"}\n'
     '{"index":{"_id":"1"}}\n{"kw":"b"}\n'
     '{"index":{"_id":"2"}}\n{"plain":"still none"}\n'),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 3..199", "POST", "/_bulk", None, _tv_bulk(3, 197)),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 200..259", "POST", "/_bulk", None, _tv_bulk(200, 60)),
    ("refresh", "POST", "/_refresh", None, None),
    ("forcemerge 1 (chunks copied)", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("delete 7", "DELETE", "/_doc/7", None, None),
    ("index 260..270", "POST", "/_bulk", None, _tv_bulk(260, 11)),
    ("refresh", "POST", "/_refresh", None, None),
    ("forcemerge 1 (deletes)", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("flush", "POST", "/_flush", None, None),
]
MAPPINGS["sort_term_vectors"] = {"properties": dict(MAPPINGS["term_vectors"]["properties"], rank={"type": "integer"})}
SETTINGS["sort_term_vectors"] = {"index.sort.field": "rank", "index.sort.order": "desc"}
SCENARIOS["sort_term_vectors"] = [
    ("index 0..29", "POST", "/_bulk", None, "".join(
        '{"index":{"_id":"%d"}}\n%s\n' % (i, json.dumps(dict(_tv_doc(i), rank=(i * 13) % 17))) for i in range(30))),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 30..59", "POST", "/_bulk", None, "".join(
        '{"index":{"_id":"%d"}}\n%s\n' % (i, json.dumps(dict(_tv_doc(i), rank=(i * 5) % 11))) for i in range(30, 60))),
    ("refresh", "POST", "/_refresh", None, None),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("flush", "POST", "/_flush", None, None),
]


# match_only_text: tokens indexed DOCS-only without norms, nothing stored,
# no doc values; every value, indexed or not, lands in _field_names; a
# multi-field of a keyword; merged after a delete
def _mot_bulk(start, n):
    words = ["quick", "brown", "fox", "jumps", "over", "lazy", "dog", "Again", "and", "again"]
    lines = []
    for i in range(start, start + n):
        doc = {"t": " ".join(words[(i + j) % len(words)] for j in range(i % 7 + 1))}
        if i % 3 == 0:
            doc["u"] = "not indexed %d" % i
        if i % 4 == 0:
            doc["k"] = "Key %d" % (i % 5)
        if i % 5 == 0:
            doc["t"] = [doc["t"], None, "second value"]
        lines.append('{"index":{"_id":"%d"}}' % i)
        lines.append(json.dumps(doc))
    return "\n".join(lines) + "\n"


MAPPINGS["match_only_text"] = {"properties": {
    "t": {"type": "match_only_text"},
    "u": {"type": "match_only_text", "index": False},
    "k": {"type": "keyword", "fields": {"m": {"type": "match_only_text"}}},
}}
SCENARIOS["match_only_text"] = [
    ("index 0..49", "POST", "/_bulk", None, _mot_bulk(0, 50)),
    ("refresh", "POST", "/_refresh", None, None),
    ("index 50..99", "POST", "/_bulk", None, _mot_bulk(50, 50)),
    ("refresh", "POST", "/_refresh", None, None),
    ("delete 7", "DELETE", "/_doc/7", None, None),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("flush", "POST", "/_flush", None, None),
]


# flattened: the root's terms and doc values (written when it indexes
# terms) and the keyed field's `key\0value` terms and doc values; doc
# values only, no doc values (_field_names), ignore_above, null_value,
# depth, arrays, empty objects; one segment per document, then merged
MAPPINGS["flattened"] = {"properties": {
    "f": {"type": "flattened"},
    "dv": {"type": "flattened", "index": False},
    "g": {"type": "flattened", "ignore_above": 10},
    "nv": {"type": "flattened", "null_value": "NULL"},
    "nd": {"type": "flattened", "doc_values": False},
    "opt": {"type": "flattened", "eager_global_ordinals": True, "index_options": "freqs"},
    "none": {"type": "flattened", "index": False, "doc_values": False},
    "other": {"type": "long"},
}}
_FLATTENED_DOCS = [
    {"f": {"a": "x", "b": {"c": "y", "d": ["z1", "z2"]}, "n": 42, "t": True, "fl": 1.5},
     "dv": {"key": "Foo"}, "g": {"k": "longvalue12345", "j": ["short", "muchlongervalue"]}},
    {"f": {"a": "X", "A": "x", "e": None}, "dv": {"KEY": "foo"}, "g": {"k": "short"}, "nv": {"k": None, "l": [None, "v"]}},
    {"f": {"a": ["x", "w"], "b": {"c": "q"}}, "nv": {"k": "real"}, "nd": {"k": "v"}},
    {"f": {}, "nd": {}},
    {"f": {"a.b": "dotted", "a": {"b": "nested"}}},
    {"other": 1},
    {"f": {"k1": "alpha", "k2": "beta", "k10": "gamma", "": "emptykey"}},
    {"f": None, "g": None, "opt": {"a": ["b", "a", "b"]}},
    {"none": {"a": "b"}, "f": {"date": "2020-01-01", "num": "10", "num2": "9"}},
]


def _flattened_bulk(start, n):
    lines = []
    for i in range(start, start + n):
        doc = {"f": {"k%d" % (i % 4): "v%d" % (i % 7), "o": {"p": ["q%d" % (i % 3), "r"]}}}
        if i % 3 == 0:
            doc["dv"] = {"a": "A%d" % (i % 5)}
        if i % 4 == 0:
            doc["g"] = {"s": "tiny", "l": "x" * (5 + i % 10)}
        if i % 5 == 0:
            doc["nd"] = {"z": i}
        lines.append('{"index":{"_id":"b%d"}}' % i)
        lines.append(json.dumps(doc))
    return "\n".join(lines) + "\n"


SCENARIOS["flattened"] = [
    step
    for i, doc in enumerate(_FLATTENED_DOCS, 1)
    for step in [("index %d" % i, "PUT", "/_doc/%d" % i, doc, None), ("refresh", "POST", "/_refresh", None, None)]
] + [
    ("index b0..39", "POST", "/_bulk", None, _flattened_bulk(0, 40)),
    ("refresh", "POST", "/_refresh", None, None),
    ("delete 3", "DELETE", "/_doc/3", None, None),
    ("forcemerge 1", "POST", "/_forcemerge?max_num_segments=1", None, None),
    ("flush", "POST", "/_flush", None, None),
]
MAPPINGS["flattened_one"] = MAPPINGS["flattened"]
SCENARIOS["flattened_one"] = [
    ("index 1..9, b0..39", "POST", "/_bulk", None, "".join(
        '{"index":{"_id":"%d"}}\n%s\n' % (i, json.dumps(d)) for i, d in enumerate(_FLATTENED_DOCS, 1)) + _flattened_bulk(0, 40)),
    ("flush", "POST", "/_flush", None, None),
]

def call(base, method, path, body=None, raw=None):
    data = raw.encode() if raw is not None else (json.dumps(body).encode() if body is not None else None)
    ctype = "application/x-ndjson" if raw is not None else "application/json"
    req = urllib.request.Request(base + path, data=data, method=method, headers={"Content-Type": ctype} if data else {})
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            return r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()


def listing(index_dir):
    names = [f for f in os.listdir(index_dir) if f != "write.lock"]
    sis = {f[:-3] for f in names if f.endswith(".si")}

    def buffered(f):
        seg = "_" + f.split(".")[0].split("_")[1]
        # stored fields and the vector files of a field its indexing met
        # (the format's writer opens them when it adds the field)
        return f.startswith("_") and seg not in sis and f.endswith(
            (".tmp", ".fdt", ".fdm", ".tvd", ".tvm", ".vec", ".vemf", ".vfi", ".vemq", ".veq", ".vem", ".vex"))

    return sorted(f for f in names if not buffered(f))


# ---- byte comparison ----

def read_vint(b, p):
    v = shift = 0
    while True:
        x = b[p]
        p += 1
        v |= (x & 0x7F) << shift
        if x < 0x80:
            return v, p
        shift += 7


def read_string(b, p):
    n, p = read_vint(b, p)
    return b[p:p + n].decode(), p + n


def header_end(b):
    """offset after the index header (magic, name, version, id, suffix)"""
    _, p = read_string(b, 4)
    p += 4 + 16
    return p + 1 + b[p]


def masked(b):
    """bytes with the header id (and its repeats) and footer checksum zeroed"""
    b = bytearray(b)
    if len(b) >= 4 and struct.unpack(">I", b[:4])[0] == HEADER_MAGIC:
        _, p = read_string(b, 4)
        p += 4
        seg_id = bytes(b[p:p + 16])
        q = b.find(seg_id)
        while q >= 0:
            b[q:q + 16] = bytes(16)
            q = b.find(seg_id, q + 16)
    if len(b) >= FOOTER_LEN:
        b[-8:] = bytes(8)
    return bytes(b)


def field_infos(b):
    """Lucene94FieldInfosFormat records with attributes as dicts"""
    p = header_end(b)
    n, p = read_vint(b, p)
    out = []
    for _ in range(n):
        name, p = read_string(b, p)
        number, p = read_vint(b, p)
        fixed = b[p:p + 12]  # bits, index options, dv type, dv skip, dv gen
        p += 12
        count, p = read_vint(b, p)
        attrs = {}
        for _ in range(count):
            k, p = read_string(b, p)
            v, p = read_string(b, p)
            attrs[k] = v
        dims, p = read_vint(b, p)
        point = [dims]
        if dims:
            idx, p = read_vint(b, p)
            nb, p = read_vint(b, p)
            point += [idx, nb]
        vdim, p = read_vint(b, p)
        out.append((name, number, fixed, attrs, point, vdim, b[p:p + 2]))
        p += 2
    return out


def expand(d, name):
    """(sub-name, bytes) of a file; .cfs/.cfe become their entries"""
    data = open(os.path.join(d, name), "rb").read()
    if name.endswith(".cfs"):
        return []
    if not name.endswith(".cfe"):
        return [(name, data)]
    seg = name[:-4]
    cfs = open(os.path.join(d, seg + ".cfs"), "rb").read()
    p = header_end(data)
    n, p = read_vint(data, p)
    out = []
    for _ in range(n):
        suffix, p = read_string(data, p)
        off, length = struct.unpack("<qq", data[p:p + 16])  # DataOutput.writeLong is little-endian
        p += 16
        out.append((seg + suffix, cfs[off:off + length]))
    return sorted(out)


def all_files(d):
    names = sorted(f for f in os.listdir(d) if f != "write.lock" and not f.startswith("segments_"))
    return [e for n in names for e in expand(d, n)]


def compare_bytes(es_dir, cz_dir):
    es, cz = all_files(es_dir), all_files(cz_dir)
    ok = True
    if [n for n, _ in es] != [n for n, _ in cz]:
        print("file lists differ:\n es:", [n for n, _ in es], "\n cz:", [n for n, _ in cz])
        return False
    # segments written by a merge (diagnostics source=merge)
    merged = {n[:-3] for n, a in es if n.endswith(".si") and b"\x06source\x05merge" in a}
    for (n, a), (_, b) in zip(es, cz):
        ma, mb = masked(a), masked(b)
        if ma == mb:
            print(f"SAME {n} ({len(a)} bytes)")
        elif n.endswith(".si"):
            print(f"KNOWN {n}: diagnostics (D-0002)")
        elif (re.fullmatch(r"_[0-9a-z]+_[0-9a-z]+\.fnm", n) or (n.endswith(".fnm") and n[:-4] in merged)) \
                and field_infos(a) == field_infos(b):
            print(f"SAME {n} (attribute order aside: per-JVM in Elasticsearch)")
        else:
            ok = False
            first = next((i for i in range(min(len(ma), len(mb))) if ma[i] != mb[i]), min(len(ma), len(mb)))
            print(f"DIFF {n}: es {len(a)} bytes, cz {len(b)} bytes, first difference at {first}")
            print("   es:", ma[max(0, first - 8):first + 24].hex())
            print("   cz:", mb[max(0, first - 8):first + 24].hex())
    return ok


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--es", default="http://127.0.0.1:9200")
    ap.add_argument("--cz", default="http://127.0.0.1:9201")
    ap.add_argument("--es-data", default=os.path.join(ROOT, "sources/es-dist/elasticsearch-9.6.0/data/indices"))
    ap.add_argument("--cz-data", required=True)
    ap.add_argument("--dump", default=os.path.join(ROOT, "target/release/lucene-dump"))
    ap.add_argument("index")
    ap.add_argument("scenario", choices=sorted(SCENARIOS))
    a = ap.parse_args()
    nodes = {"es": (a.es, a.es_data), "cz": (a.cz, a.cz_data)}

    shards = SHARDS.get(a.scenario, 1)
    dirs = {}
    roots = {}

    def layout(node):
        """the shard index listings, and with FULL_LAYOUT the other state
        too; with SETTLE, once they hold still"""
        out = snapshot(node)
        if a.scenario in SETTLE:
            # a merge Elasticsearch's scheduler runs, or a flush or roll
            # after a write on its flush thread pool, finishes after the
            # response: wait for the layout to hold still for 300 ms
            for _ in range(30):
                time.sleep(0.3)
                again = snapshot(node)
                if again == out:
                    break
                out = again
        return out

    def snapshot(node):
        out = [listing(d) for d in dirs[node]]
        if a.scenario in FULL_LAYOUT:
            root = roots[node]
            # Elasticsearch writes the index state (dangling indices info)
            # asynchronously after applying a cluster state: let it land
            for _ in range(50):
                if not any(f.endswith(".tmp") for f in os.listdir(os.path.join(root, "_state"))):
                    break
                time.sleep(0.1)
            out.append(["_state: " + " ".join(sorted(os.listdir(os.path.join(root, "_state"))))])
            for i in range(shards):
                for sub in ("translog", "_state"):
                    out.append([f"{i}/{sub}: " + " ".join(sorted(os.listdir(os.path.join(root, str(i), sub))))])
        return out
    for node, (base, data) in nodes.items():
        call(base, "DELETE", "/" + a.index)
        before = set(os.listdir(data))
        settings = {"number_of_replicas": 0, "refresh_interval": "-1", "number_of_shards": shards}
        settings.update(SETTINGS.get(a.scenario, {}))
        st, body = call(base, "PUT", "/" + a.index, {"settings": settings, "mappings": MAPPINGS.get(a.scenario, MAPPING)})
        new = set(os.listdir(data)) - before
        if st != 200 or len(new) != 1:
            sys.exit(f"{node}: create index failed: {st} {body}")
        uuid = new.pop()
        dirs[node] = [os.path.join(data, uuid, str(i), "index") for i in range(shards)]
        roots[node] = os.path.join(data, uuid)

    ok = True
    replies = {node: [] for node in nodes}
    for label, method, path, body, raw in SCENARIOS[a.scenario]:
        if method == "SLEEP":
            time.sleep(body)
            print(f"---- {label}")
            continue
        out = {}
        for node, (base, _) in nodes.items():
            # a path may be built from the node's earlier responses (an id
            # the node derived)
            p = path(replies[node]) if callable(path) else path
            st, reply = call(base, method, f"/{a.index}{p}", body, raw)
            replies[node].append(reply)
            out[node] = (st, layout(node))
        same = out["es"] == out["cz"]
        ok &= same
        print(f"{'SAME' if same else 'DIFF'} {label}: {out['es'][0]}")
        for i in range(len(out["es"][1])):
            print(f"   es[{i}]:", " ".join(out["es"][1][i]))
            if not same:
                print(f"   cz[{i}]:", " ".join(out["cz"][1][i]), out["cz"][0])

    for shard in range(shards):
        dumps = {}
        for node in nodes:
            text = subprocess.run([a.dump, dirs[node][shard]], capture_output=True, text=True).stdout
            text = re.sub(r"\b[0-9a-f]{32}\b", "<id>", text)
            text = re.sub(r"(history_uuid|translog_uuid|force_merge_uuid) = \S+", r"\1 = <uuid>", text)
            if a.scenario in RANDOM_IDS:
                text = re.sub(r"0x[0-9a-f]{30}\b", "<auto-id>", text)
            dumps[node] = text.splitlines()
        diff = [(i, x, y) for i, (x, y) in enumerate(zip(dumps["es"], dumps["cz"])) if x != y]
        if len(dumps["es"]) != len(dumps["cz"]):
            print(f"shard {shard}: dump lengths differ", len(dumps["es"]), len(dumps["cz"]))
            ok = False
        for i, x, y in diff[:40]:
            print(f"dump line {i}: es: {x}\n             cz: {y}")
        ok &= not diff
        print(f"shard {shard} final dump:", "IDENTICAL (modulo ids)" if not diff else f"{len(diff)} lines differ",
              f"({len(dumps['es'])} lines)")

        same_bytes = compare_bytes(dirs["es"][shard], dirs["cz"][shard])
        if a.scenario in RANDOM_IDS:
            print("bytes: informational (auto-generated ids differ)")
        else:
            ok &= same_bytes
    print("RESULT:", "MATCH" if ok else "MISMATCH")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
