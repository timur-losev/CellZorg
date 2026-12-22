# SPDX-License-Identifier: AGPL-3.0-only
# Method: original (test oracle)
"""Capture ColumNAR string columns from a reference node for byte comparison.

For each case this creates `zz-col-<case>` on the reference node (index.mode
columnar, one shard, no replicas), indexes the case's documents in one bulk
request, flushes, copies the segment's six ColumNAR files (.cnd .cna .cnl .cnn
.cns .cnm) out of the node's data path and deletes the index again.

Each case lands in <out>/<case>/ as es.<ext> plus docs.txt, one line a
document: its doc id, then a tab-separated slot each, hex-encoded, `~` for a
null. Compare with:

    CZ_COLUMNAR_CASES=<out> cargo test -p es-codec --release -- --ignored columnar_oracle

Usage: python -I test-oracles/columnar_string_probe.py http://127.0.0.1:9250 <es-data-path> <out> [case...]
"""

import json
import os
import random
import shutil
import struct
import sys
import time
import urllib.request

EXTENSIONS = ["cnd", "cna", "cnl", "cnn", "cns", "cnm"]


def request(base, method, path, body=None, ndjson=False):
    data = None
    headers = {}
    if body is not None:
        if ndjson:
            data = body.encode("utf-8")
            headers["Content-Type"] = "application/x-ndjson"
        else:
            data = json.dumps(body).encode("utf-8")
            headers["Content-Type"] = "application/json"
    req = urllib.request.Request(base + path, data=data, method=method, headers=headers)
    try:
        with urllib.request.urlopen(req) as resp:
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


def segment_files(segment_dir):
    """Every file of the directory, those inside compound files included."""
    files = {}
    for f in os.listdir(segment_dir):
        path = os.path.join(segment_dir, f)
        if f.endswith(".cfe"):
            seg = f[:-4]
            b = open(path, "rb").read()
            data = open(path[:-4] + ".cfs", "rb").read()
            n, p = read_vint(b, skip_index_header(b, 0))
            for _ in range(n):
                name, p = read_string(b, p)
                off, ln = struct.unpack("<qq", b[p:p + 16])
                p += 16
                files[seg + name] = data[off:off + ln]
        elif f.endswith((".cnd", ".cna", ".cnl", ".cnn", ".cns", ".cnm")):
            files[f] = open(path, "rb").read()
    return files


def words(rng, n, alphabet="abcdefghijklmnopqrstuvwxyz", lo=1, hi=12):
    return ["".join(rng.choice(alphabet) for _ in range(rng.randint(lo, hi))) for _ in range(n)]


def build_cases():
    rng = random.Random(42)
    cases = {}
    # few repeated terms: a dictionary column, one slot a document
    colors = ["red", "green", "blue", "yellow"]
    cases["dict-single"] = ({}, [rng.choice(colors) for _ in range(300)])
    # the same, written single-valued (raw bytes, PLAIN framing)
    cases["dict-plain"] = ({"multi_value": False}, [rng.choice(colors) for _ in range(300)])
    # all distinct values: a plain column with lengths
    cases["plain-distinct"] = ({}, words(rng, 400))
    # one length, all distinct: a plain column of constant length
    cases["plain-constant"] = ({"multi_value": False}, ["%08d" % rng.randint(0, 10**8) for _ in range(500)])
    # multi-valued arrays, some documents several slots
    vocab = words(rng, 20)
    cases["dict-multi"] = (
        {},
        [[rng.choice(vocab) for _ in range(rng.randint(1, 4))] for _ in range(250)],
    )
    # sparse: documents without the field
    cases["sparse"] = ({}, [rng.choice(colors) if i % 3 == 0 else None for i in range(600)])
    # a frequent head and a long tail: a dictionary with escapes
    tail = words(rng, 600, lo=6, hi=20)
    cases["escapes"] = ({}, [rng.choice(colors) if rng.random() < 0.95 else rng.choice(tail) for _ in range(5000)])
    # many repeats: runs in the plain value stream
    cases["runs"] = ({}, [w for w in words(rng, 60, lo=20, hi=40) for _ in range(rng.randint(1, 6))])
    # enough ordinals for the compressed-ordinal trial (2 x 2048)
    cases["many-ordinals"] = ({}, [colors[(i // 7) % 4] for i in range(6000)])
    # null slots inside arrays, empty arrays, a lone null
    cases["nulls"] = (
        {},
        [rng.choice([["a", None, "b"], [None], [], None, "c", ["c", "c"], [None, None, "d"]]) for _ in range(400)],
    )
    # more distinct bytes than the survey's table holds: evictions
    head = words(rng, 8, lo=3, hi=6)
    cases["evictions"] = (
        {},
        [rng.choice(head) if rng.random() < 0.5 else "".join(rng.choice("0123456789abcdef") for _ in range(24)) for _ in range(60000)],
    )
    return cases


def slots_of(value):
    if value is None:
        return None
    if isinstance(value, list):
        # a top-level empty array records no value at all (only one nested
        # in another array keeps an empty slot list)
        return value or None
    return [value]


def capture(base, data_path, out, name, params, values):
    index = "zz-col-" + name
    request(base, "DELETE", "/" + index)
    status, body = request(base, "PUT", "/" + index, {
        "settings": {"index": {"mode": "columnar", "number_of_shards": 1, "number_of_replicas": 0, "refresh_interval": "-1"}},
        "mappings": {"properties": {"k": dict({"type": "keyword"}, **params)}},
    })
    if status != 200:
        raise SystemExit("create %s: %s %s" % (index, status, body))
    try:
        lines = []
        for i, value in enumerate(values):
            lines.append(json.dumps({"index": {"_id": str(i)}}))
            lines.append(json.dumps({} if value is None else {"k": value}))
        status, body = request(base, "POST", "/" + index + "/_bulk", "\n".join(lines) + "\n", ndjson=True)
        if status != 200 or body.get("errors"):
            raise SystemExit("bulk %s: %s %s" % (index, status, json.dumps(body)[:500]))
        request(base, "POST", "/" + index + "/_flush")
        status, body = request(base, "GET", "/" + index + "/_settings")
        uuid = body[index]["settings"]["index"]["uuid"]
        segment_dir = os.path.join(data_path, "indices", uuid, "0", "index")
        files = segment_files(segment_dir)
        metas = [f for f in files if f.endswith(".cnm")]
        if len(metas) != 1:
            raise SystemExit("%s: expected one ColumNAR segment, found %s" % (index, metas))
        stem = metas[0][: -len(".cnm")]
        case_dir = os.path.join(out, name)
        shutil.rmtree(case_dir, ignore_errors=True)
        os.makedirs(case_dir)
        for ext in EXTENSIONS:
            with open(os.path.join(case_dir, "es." + ext), "wb") as f:
                f.write(files[stem + "." + ext])
        with open(os.path.join(case_dir, "docs.txt"), "wb") as f:
            f.write(("maxdoc\t%d\n" % len(values)).encode())
            for doc, value in enumerate(values):
                slots = slots_of(value)
                if slots is None:
                    continue
                cells = [str(doc)] + ["~" if s is None else s.encode("utf-8").hex() for s in slots]
                f.write(("\t".join(cells) + "\n").encode())
        print("%s: %s (%d docs)" % (name, stem, len(values)))
    finally:
        request(base, "DELETE", "/" + index)


def main():
    if len(sys.argv) < 4:
        raise SystemExit(__doc__)
    base, data_path, out = sys.argv[1], sys.argv[2], sys.argv[3]
    wanted = sys.argv[4:]
    cases = build_cases()
    for name, (params, values) in cases.items():
        if wanted and name not in wanted:
            continue
        capture(base, data_path, out, name, params, values)
        time.sleep(0.2)


if __name__ == "__main__":
    main()
