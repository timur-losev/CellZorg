# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box probe driver for specs/jdk-regex (Unicode tables).
# Shared helpers for the p30_* drivers: chunking of the code-point space, run
# merging, TSV writing.  Requests go only to POST /_scripts/painless/_execute
# on 127.0.0.1:9250 (via pl.execute).  No JDK or Elasticsearch source consulted.
import json
import os
import sys
import time
import urllib.request

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from pl import execute, short  # noqa: E402

HERE = os.path.dirname(os.path.abspath(__file__))
PROBES = os.path.dirname(HERE)
TABLES = os.path.join(PROBES, "tables")
MAXCP = 0x10FFFF
CHUNK = 0x10000
SUR_LO, SUR_HI = 0xD800, 0xDFFF


def jvm_info():
    url = ("http://127.0.0.1:9250/_nodes/jvm?filter_path="
           "nodes.*.jvm.version,nodes.*.jvm.vm_name,nodes.*.jvm.vm_version")
    with urllib.request.urlopen(url, timeout=30) as r:
        d = json.loads(r.read().decode("utf-8"))
    j = list(d["nodes"].values())[0]["jvm"]
    return "JDK %s (%s %s)" % (j["version"], j["vm_name"], j["vm_version"])


def chunks(size=CHUNK):
    lo = 0
    while lo <= MAXCP:
        yield lo, min(lo + size - 1, MAXCP)
        lo += size


def run(source, params, tries=5):
    """Execute and return the string result; retry on compile-rate limits."""
    for i in range(tries):
        resp = execute(source, params)
        if "result" in resp:
            return resp["result"]
        s = short(resp)
        if "compilations" in s or "circuit_breaking" in s:
            sys.stderr.write("rate limited, sleeping: %s\n" % s[:200])
            time.sleep(30 * (i + 1))
            continue
        raise RuntimeError(s)
    raise RuntimeError("giving up after retries")


def merge(runs):
    """runs: iterable of (lo, hi) or (lo, hi, value).  Returns sorted,
    maximal, non-overlapping runs; raises on overlap."""
    rs = sorted(runs, key=lambda r: r[0])
    out = []
    for r in rs:
        r = list(r)
        if out and r[0] <= out[-1][1]:
            raise ValueError("overlap %r %r" % (out[-1], r))
        if out and r[0] == out[-1][1] + 1 and r[2:] == out[-1][2:]:
            out[-1][1] = r[1]
        else:
            out.append(r)
    return [tuple(x) for x in out]


def split_gap(lo, hi):
    """A run reported from a string built without surrogates may jump the
    D800-DFFF gap; split it."""
    if lo < SUR_LO and hi > SUR_HI:
        return [(lo, SUR_LO - 1), (SUR_HI + 1, hi)]
    return [(lo, hi)]


def write_tsv(name, header, rows):
    os.makedirs(TABLES, exist_ok=True)
    lines = ["# " + header]
    for r in rows:
        lines.append("\t".join(("%X" % x) if (i < 2 and isinstance(x, int)) else str(x)
                               for i, x in enumerate(r)))
    data = ("\n".join(lines) + "\n").encode("utf-8")
    with open(os.path.join(TABLES, name), "wb") as f:
        f.write(data)
    return len(rows)


def read_tsv(name):
    rows = []
    with open(os.path.join(TABLES, name), "rb") as f:
        for line in f.read().decode("utf-8").split("\n"):
            if not line or line.startswith("#"):
                continue
            parts = line.split("\t")
            rows.append(parts)
    return rows


def ranges_of(name):
    """Range file -> list of (lo, hi, *values) with ints for lo/hi."""
    return [tuple([int(p[0], 16), int(p[1], 16)] + p[2:]) for p in read_tsv(name)]
