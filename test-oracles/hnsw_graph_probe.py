# SPDX-License-Identifier: AGPL-3.0-only
# Method: original (test oracle)
#
# HNSW graph oracle: indexes the same dense vectors into a reference node and
# a target node (optionally deleting some and force-merging the segments into
# one), then
#   1. compares the vector files of the shard's live segments (the graph's
#      .vem and .vex, the flat, quantized and binarized files under them,
#      also inside compound files) byte for byte, after zeroing the segment
#      id of the index header and dropping the footer checksum;
#   2. compares 96 knn searches per case (6 query vectors, 4 k/num_candidates
#      pairs, 4 filters) hit for hit, ids and scores, and counts how many of
#      the reference's unfiltered results differ from the exact top k (so a
#      match is not one of exhaustive searches only).
#
#   python -I test-oracles/hnsw_graph_probe.py http://127.0.0.1:9250 <ref data path> \
#       http://127.0.0.1:9203 <target data path> [case ...]
#
# (an address, not localhost: on Windows each localhost connection first
# tries ::1 and waits a second). The data paths are the nodes' path.data:
# the graph files are read from the single shard's directory.
#
# Each case creates the index zz-hnsw-<case> on both nodes and deletes it at
# the end. No other write may run on either node meanwhile.

import glob
import json
import math
import os
import random
import struct
import sys
import urllib.error
import urllib.request

# name: (element_type, dims, similarity, documents, index_options, segments[,
# index settings[, after]]); after: {"delete": [(segment, modulo), ...]} deletes
# the documents of a segment whose number is a multiple of modulo, "merge":
# force-merges the shard into one segment, "nested": n puts the vectors in
# nested objects (field props.v), 1 + i % n of them under document i, and
# searches them diversified by document
SORTED = {"index.sort.field": "rank", "index.sort.order": "desc"}
MERGE = {"merge": True}
CASES = {
    "f37-l2": ("float", 37, "l2_norm", 1100, {"type": "hnsw", "m": 16, "ef_construction": 100}, 1),
    "f64-dot": ("float", 64, "dot_product", 1100, {"type": "hnsw", "m": 8, "ef_construction": 50}, 1),
    "f13-mip": ("float", 13, "max_inner_product", 1200, {"type": "hnsw", "m": 16, "ef_construction": 100}, 1),
    "f24-cos": ("float", 24, "cosine", 1100, {"type": "hnsw", "m": 12, "ef_construction": 64}, 1),
    "b20-cos": ("byte", 20, "cosine", 1100, None, 1),
    "b33-l2": ("byte", 33, "l2_norm", 1300, {"type": "hnsw", "m": 6, "ef_construction": 30}, 1),
    "b16-dot": ("byte", 16, "dot_product", 1100, None, 1),
    "f48-lowrecall": ("float", 48, "l2_norm", 4000, {"type": "hnsw", "m": 4, "ef_construction": 10}, 1),
    "b40-twoseg": ("byte", 40, "l2_norm", 2400, {"type": "hnsw", "m": 5, "ef_construction": 12}, 2),
    "f40-twoseg": ("float", 40, "max_inner_product", 2600, {"type": "hnsw", "m": 6, "ef_construction": 16}, 2),
    # the quantized formats build the graph over the raw vectors
    "q8-l2": ("float", 32, "l2_norm", 1100, {"type": "int8_hnsw", "m": 16, "ef_construction": 100}, 1),
    "q4-cos": ("float", 24, "cosine", 1100, {"type": "int4_hnsw", "m": 8, "ef_construction": 40}, 1),
    "q8-mip-twoseg": ("float", 20, "max_inner_product", 2400, {"type": "int8_hnsw", "m": 6, "ef_construction": 20}, 2),
    "q8-default": ("float", 16, "dot_product", 1100, None, 1),
    "bbq-dot": ("float", 64, "dot_product", 2600, {"type": "bbq_hnsw", "m": 16, "ef_construction": 100}, 1),
    "bbq-l2-low": ("float", 96, "l2_norm", 2600, {"type": "bbq_hnsw", "m": 6, "ef_construction": 16}, 1),
    # Hamming similarity; bfloat16 vectors build over the full floats
    "bit64": ("bit", 64, "l2_norm", 1100, {"type": "hnsw", "m": 8, "ef_construction": 40}, 1),
    "bf16-l2": ("bfloat16", 32, "l2_norm", 1100, {"type": "hnsw", "m": 12, "ef_construction": 50}, 1),
    "bf16-q8": ("bfloat16", 24, "cosine", 1100, {"type": "int8_hnsw", "m": 10, "ef_construction": 30}, 1),
    # an index sort renumbers the flushed graph
    "sorted-f": ("float", 24, "l2_norm", 1100, {"type": "hnsw", "m": 8, "ef_construction": 32}, 1, SORTED),
    "sorted-b-twoseg": ("byte", 16, "cosine", 2400, {"type": "hnsw", "m": 6, "ef_construction": 20}, 2, SORTED),
    "sorted-q4": ("float", 32, "l2_norm", 1100, {"type": "int4_hnsw", "m": 8, "ef_construction": 40}, 1, SORTED),
    # merges: the largest graph copied, the others joined
    "merge-f3": ("float", 24, "l2_norm", 3000, {"type": "hnsw", "m": 8, "ef_construction": 32}, 3, {}, MERGE),
    "merge-fdot2": ("float", 32, "dot_product", 2200, {"type": "hnsw", "m": 6, "ef_construction": 24}, 2, {}, MERGE),
    "merge-fmip3": ("float", 13, "max_inner_product", 2700, {"type": "hnsw", "m": 10, "ef_construction": 40}, 3, {}, MERGE),
    "merge-fcos2": ("float", 20, "cosine", 2200, {"type": "hnsw", "m": 8, "ef_construction": 30}, 2, {}, MERGE),
    "merge-b3": ("byte", 20, "cosine", 3000, {"type": "hnsw", "m": 8, "ef_construction": 30}, 3, {}, MERGE),
    "merge-bl2": ("byte", 33, "l2_norm", 2200, {"type": "hnsw", "m": 6, "ef_construction": 20}, 2, {}, MERGE),
    "merge-bdot": ("byte", 16, "dot_product", 2200, None, 2, {}, MERGE),
    "merge-bit": ("bit", 64, "l2_norm", 2200, {"type": "hnsw", "m": 8, "ef_construction": 40}, 2, {}, MERGE),
    # segments too small for a graph: the merged graph is built from scratch
    "merge-small": ("float", 16, "l2_norm", 600, {"type": "hnsw", "m": 8, "ef_construction": 32}, 6, {}, MERGE),
    "merge-bf16": ("bfloat16", 32, "l2_norm", 2200, {"type": "hnsw", "m": 8, "ef_construction": 32}, 2, {}, MERGE),
    "merge-bf16-dot": ("bfloat16", 24, "dot_product", 2200, {"type": "hnsw", "m": 6, "ef_construction": 24}, 2, {}, MERGE),
    # deletions in a smaller segment: its live vectors are inserted last
    "merge-del-small": ("float", 24, "l2_norm", 2500, {"type": "hnsw", "m": 8, "ef_construction": 32}, 2, {},
                        {"merge": True, "delete": [(1, 3)]}),
    # scalar-quantized merges score on the merged quantized vectors
    "merge-q8-l2": ("float", 32, "l2_norm", 2400, {"type": "int8_hnsw", "m": 8, "ef_construction": 32}, 2, {}, MERGE),
    "merge-q8-dot3": ("float", 24, "dot_product", 3000, {"type": "int8_hnsw", "m": 6, "ef_construction": 24}, 3, {}, MERGE),
    "merge-q8-mip": ("float", 20, "max_inner_product", 2400, {"type": "int8_hnsw", "m": 8, "ef_construction": 30}, 2, {}, MERGE),
    "merge-q8-default": ("float", 16, "cosine", 2400, None, 2, {}, MERGE),
    "merge-q4-l2": ("float", 32, "l2_norm", 2400, {"type": "int4_hnsw", "m": 8, "ef_construction": 32}, 2, {}, MERGE),
    "merge-q4-dot": ("float", 24, "dot_product", 2400, {"type": "int4_hnsw", "m": 6, "ef_construction": 24}, 2, {}, MERGE),
    "merge-bf16-q8": ("bfloat16", 24, "l2_norm", 2400, {"type": "int8_hnsw", "m": 8, "ef_construction": 30}, 2, {}, MERGE),
    "merge-q8-del": ("float", 24, "l2_norm", 2500, {"type": "int8_hnsw", "m": 8, "ef_construction": 32}, 2, {},
                     {"merge": True, "delete": [(1, 3)]}),
    # binarized merges score each merged vector's 4-bit query
    "merge-bbq-l2": ("float", 64, "l2_norm", 2600, {"type": "bbq_hnsw", "m": 8, "ef_construction": 32}, 2, {}, MERGE),
    "merge-bbq-dot3": ("float", 96, "dot_product", 3300, {"type": "bbq_hnsw", "m": 6, "ef_construction": 24}, 3, {}, MERGE),
    "merge-bbq-mip": ("float", 64, "max_inner_product", 2600, {"type": "bbq_hnsw", "m": 8, "ef_construction": 30}, 2, {}, MERGE),
    "merge-bbq-default": ("float", 384, "cosine", 1400, None, 2, {}, MERGE),
    "merge-bf16-bbq": ("bfloat16", 64, "l2_norm", 2600, {"type": "bbq_hnsw", "m": 8, "ef_construction": 32}, 2, {}, MERGE),
    # deletions in the largest segment: its graph is repaired, whose
    # rebalancing draws from an unseeded random in Lucene (D-0079)
    "merge-del-largest": ("float", 24, "l2_norm", 2500, {"type": "hnsw", "m": 8, "ef_construction": 32}, 2, {},
                          {"merge": True, "delete": [(0, 4)]}),
    # sorted merges interleave the segments' documents: the merged
    # ordinals follow the merged documents
    "merge-sorted-f": ("float", 24, "l2_norm", 2400, {"type": "hnsw", "m": 8, "ef_construction": 32}, 2, SORTED, MERGE),
    "merge-sorted-b3": ("byte", 16, "cosine", 3000, {"type": "hnsw", "m": 6, "ef_construction": 20}, 3, SORTED, MERGE),
    "merge-sorted-q8": ("float", 32, "dot_product", 2400, {"type": "int8_hnsw", "m": 8, "ef_construction": 32}, 2, SORTED,
                        MERGE),
    "merge-sorted-q4": ("float", 32, "l2_norm", 2400, {"type": "int4_hnsw", "m": 8, "ef_construction": 40}, 2, SORTED,
                        MERGE),
    "merge-sorted-bbq": ("float", 96, "l2_norm", 2400, {"type": "bbq_hnsw", "m": 8, "ef_construction": 32}, 2, SORTED,
                         MERGE),
    "merge-sorted-bf16": ("bfloat16", 32, "l2_norm", 2400, {"type": "hnsw", "m": 8, "ef_construction": 32}, 2, SORTED,
                          MERGE),
    "merge-sorted-del": ("float", 24, "l2_norm", 2500, {"type": "hnsw", "m": 8, "ef_construction": 32}, 2, SORTED,
                         {"merge": True, "delete": [(0, 4), (1, 5)]}),
    "merge-sorted-flat": ("float", 24, "l2_norm", 2400, {"type": "int8_flat"}, 2, SORTED, MERGE),
    # nested vectors: the graph walk keeps each document's best vector
    "nested-f": ("float", 24, "l2_norm", 900, {"type": "hnsw", "m": 8, "ef_construction": 32}, 1, {}, {"nested": 3}),
    "nested-fdot2": ("float", 16, "dot_product", 1400, {"type": "hnsw", "m": 6, "ef_construction": 24}, 2, {},
                     {"nested": 4}),
    "nested-b": ("byte", 20, "cosine", 900, {"type": "hnsw", "m": 8, "ef_construction": 32}, 1, {}, {"nested": 3}),
    "nested-q8": ("float", 32, "l2_norm", 900, None, 1, {}, {"nested": 3}),
    "nested-bbq": ("float", 96, "l2_norm", 900, {"type": "bbq_hnsw", "m": 8, "ef_construction": 32}, 1, {},
                   {"nested": 3}),
    "nested-del-merge": ("float", 24, "l2_norm", 1400, {"type": "hnsw", "m": 8, "ef_construction": 32}, 2, {},
                         {"nested": 3, "merge": True, "delete": [(0, 5)]}),
}


def req(base, method, path, body=None, ndjson=False):
    data = None
    headers = {}
    if body is not None:
        data = body.encode() if ndjson else json.dumps(body).encode()
        headers["Content-Type"] = "application/x-ndjson" if ndjson else "application/json"
    r = urllib.request.Request(base + path, data=data, method=method, headers=headers)
    try:
        with urllib.request.urlopen(r, timeout=600) as resp:
            return resp.status, json.loads(resp.read() or b"null")
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read() or b"null")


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


def skip_index_header(b, p):
    assert struct.unpack(">I", b[p:p + 4])[0] == 0x3FD76C17
    _, p = read_string(b, p + 4)
    p += 4 + 16
    return p + 1 + b[p]


def compound_entries(cfe_path, cfs_path):
    b = open(cfe_path, "rb").read()
    data = open(cfs_path, "rb").read()
    n, p = read_vint(b, skip_index_header(b, 0))
    out = {}
    for _ in range(n):
        name, p = read_string(b, p)
        off, ln = struct.unpack("<qq", b[p:p + 16])
        p += 16
        out[name] = data[off:off + ln]
    return out


def normalize(b):
    # the index header's segment id and the footer's checksum differ
    _, p = read_string(b, 4)
    p += 4
    return b[:p] + bytes(16) + b[p + 16:-8]


VECTOR_FILES = (".vem", ".vex", ".vemf", ".vec", ".vfi", ".vemq", ".veq", ".vemb", ".veb")


def graph_files(base, data_path, index):
    _, settings = req(base, "GET", "/" + index + "/_settings")
    uuid = settings[index]["settings"]["index"]["uuid"]
    _, segments = req(base, "GET", "/" + index + "/_segments")
    live = set(segments["indices"][index]["shards"]["0"][0]["segments"])
    d = data_path + "/indices/" + uuid + "/0/index"
    files = {}
    for cfe in glob.glob(d + "/*.cfe"):
        seg = os.path.basename(cfe)[:-4]
        if seg in live:
            for name, data in compound_entries(cfe, cfe[:-4] + ".cfs").items():
                files[seg + name] = data
    for f in os.listdir(d):
        if f.endswith(VECTOR_FILES) and f.split(".")[0].split("_")[1] in {s[1:] for s in live}:
            files[f] = open(d + "/" + f, "rb").read()
    return {k: v for k, v in files.items() if k.endswith(VECTOR_FILES)}


def random_vector(rnd, element, dims, sim):
    if element == "bit":
        return [rnd.randint(-128, 127) for _ in range(dims // 8)]
    if element == "byte":
        return [rnd.randint(-128, 127) for _ in range(dims)]
    v = [round(rnd.uniform(-1, 1), 4) for _ in range(dims)]
    if sim == "dot_product":
        norm = math.sqrt(sum(x * x for x in v))
        v = [x / norm for x in v]
    return v


def setup(base, index, case):
    element, dims, sim, n, io, parts = CASES[case][:6]
    extra = CASES[case][6] if len(CASES[case]) > 6 else {}
    after = CASES[case][7] if len(CASES[case]) > 7 else {}
    nested = after.get("nested")
    req(base, "DELETE", "/" + index)
    field = {"type": "dense_vector", "dims": dims, "similarity": sim, "element_type": element, "index": True}
    if io:
        field["index_options"] = io
    props = {"tag": {"type": "keyword"}, "rank": {"type": "integer"}}
    if nested:
        props["props"] = {"type": "nested", "properties": {"v": field, "tag": {"type": "keyword"}}}
    else:
        props["v"] = field
    st, r = req(base, "PUT", "/" + index, {
        "settings": dict({"number_of_shards": 1, "number_of_replicas": 0, "refresh_interval": -1}, **extra),
        "mappings": {"properties": props},
    })
    assert st == 200, (base, r)
    rnd = random.Random(sum(map(ord, case)))
    if nested:
        vs = [[random_vector(rnd, element, dims, sim) for _ in range(1 + i % nested)] for i in range(n)]
    else:
        vs = [random_vector(rnd, element, dims, sim) for _ in range(n)]
    per = (n + parts - 1) // parts
    for p in range(parts):
        lines = []
        for i in range(p * per, min(n, (p + 1) * per)):
            lines.append(json.dumps({"index": {"_id": str(i)}}))
            doc = {"tag": "t%d" % (i % 7), "rank": i * 7919 % 10007}
            if nested:
                doc["props"] = [{"v": v, "tag": "c%d" % ((i + j) % 3)} for j, v in enumerate(vs[i])]
            else:
                doc["v"] = vs[i]
            lines.append(json.dumps(doc))
        st, r = req(base, "POST", "/" + index + "/_bulk", "\n".join(lines) + "\n", ndjson=True)
        assert st == 200 and not r["errors"], (base, str(r)[:500])
        st, r = req(base, "POST", "/" + index + "/_flush")
        assert st == 200, (base, r)
    deleted = 0
    if after.get("delete"):
        lines = []
        for part, modulo in after["delete"]:
            for i in range(part * per, min(n, (part + 1) * per)):
                if i % modulo == 0:
                    lines.append(json.dumps({"delete": {"_id": str(i)}}))
                    deleted += 1
        st, r = req(base, "POST", "/" + index + "/_bulk", "\n".join(lines) + "\n", ndjson=True)
        assert st == 200 and not r["errors"], (base, str(r)[:500])
        st, r = req(base, "POST", "/" + index + "/_flush")
        assert st == 200, (base, r)
    if after.get("merge"):
        st, r = req(base, "POST", "/" + index + "/_forcemerge?max_num_segments=1")
        assert st == 200, (base, r)
        st, r = req(base, "POST", "/" + index + "/_flush")
        assert st == 200, (base, r)
    st, r = req(base, "POST", "/" + index + "/_refresh")
    assert st == 200, (base, r)
    _, r = req(base, "GET", "/" + index + "/_count")
    assert r["count"] == n - deleted, (base, r)


def compare_files(ref, ref_data, target, target_data, index):
    a = graph_files(ref, ref_data, index)
    b = graph_files(target, target_data, index)
    ok = bool(a)
    for k in sorted(a):
        if k not in b:
            print("  missing on the target:", k)
            ok = False
        elif normalize(a[k]) != normalize(b[k]):
            x, y = normalize(a[k]), normalize(b[k])
            first = next((i for i in range(min(len(x), len(y))) if x[i] != y[i]), None)
            print("  DIFF %s: %d vs %d bytes, first difference at %s" % (k, len(x), len(y), first))
            ok = False
    return ok, len(a)


def compare_searches(ref, target, index, case):
    element, dims, sim, n = CASES[case][:4]
    nested = (CASES[case][7] if len(CASES[case]) > 7 else {}).get("nested")
    path = "props.v" if nested else "v"
    rnd = random.Random(7 + sum(map(ord, case)))
    filters = [None, {"term": {"tag": "t3"}}, {"bool": {"must_not": {"term": {"tag": "t0"}}}},
               {"terms": {"props.tag": ["c1", "c2"]}} if nested else {"terms": {"tag": ["t1", "t2", "t4"]}}]
    total = same = approximate = 0
    for qi in range(6):
        q = random_vector(rnd, element, dims, sim)
        for k, nc in ((5, 10), (10, 50), (10, 100), (3, 150)):
            for f in filters:
                knn = {"field": path, "query_vector": q, "k": k, "num_candidates": nc}
                if f:
                    knn["filter"] = f
                body = {"knn": knn, "size": k, "_source": False}
                ra = req(ref, "POST", "/" + index + "/_search", body)
                rb = req(target, "POST", "/" + index + "/_search", body)
                ha = [(h["_id"], h["_score"]) for h in ra[1]["hits"]["hits"]] if ra[0] == 200 else ra
                hb = [(h["_id"], h["_score"]) for h in rb[1]["hits"]["hits"]] if rb[0] == 200 else rb
                total += 1
                if f is None and ra[0] == 200:
                    exact_knn = {"knn": {"field": path, "query_vector": q, "num_candidates": 10000, "k": 10000}}
                    if nested:
                        exact_knn = {"nested": {"path": "props", "query": exact_knn, "score_mode": "max"}}
                    exact = {"size": k, "_source": False, "query": exact_knn}
                    _, re = req(ref, "POST", "/" + index + "/_search", exact)
                    if [h["_id"] for h in re["hits"]["hits"]] != [h[0] for h in ha]:
                        approximate += 1
                if ha == hb:
                    same += 1
                else:
                    print("  DIFF q%d k=%d num_candidates=%d filter=%s" % (qi, k, nc, json.dumps(f)))
                    print("    reference:", str(ha)[:400])
                    print("    target:   ", str(hb)[:400])
    return same, total, approximate


def main():
    if len(sys.argv) < 5:
        sys.exit(__doc__ or "usage: hnsw_graph_probe.py REF REF_DATA TARGET TARGET_DATA [case ...]")
    ref, ref_data, target, target_data = sys.argv[1:5]
    cases = sys.argv[5:] or list(CASES)
    failed = 0
    for case in cases:
        index = "zz-hnsw-" + case
        try:
            for base in (ref, target):
                setup(base, index, case)
            files_ok, files = compare_files(ref, ref_data, target, target_data, index)
            same, total, approximate = compare_searches(ref, target, index, case)
            ok = files_ok and same == total
            failed += not ok
            print("%s %s: %d vector files %s, searches %d/%d (approximate != exact on the reference: %d)" % (
                "ok  " if ok else "FAIL", case, files, "equal" if files_ok else "DIFFER", same, total, approximate))
        finally:
            for base in (ref, target):
                req(base, "DELETE", "/" + index)
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
