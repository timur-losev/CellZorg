# SPDX-License-Identifier: AGPL-3.0-only
# Method: original.
"""HTTP differential (TESTING.md L2): send each request to real ES (:9200) and cz-node (:9201),
normalize "took", compare status + body bytes exactly.

Usage: python -I diff_http.py <cases.json>
cases: [{"method": "GET", "path": "/spike6/_search", "body": {...} | null}, ...]
"""
import json
import re
import sys
import urllib.request
import urllib.error

def call(port, case):
    data = None
    headers = {}
    if case.get("body") is not None:
        data = json.dumps(case["body"]).encode()
        headers["Content-Type"] = "application/json"
    req = urllib.request.Request(f"http://127.0.0.1:{port}{case['path']}", data=data,
                                 method=case["method"], headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            return r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()

def norm(body):
    return re.sub(r'"took":\d+', '"took":0', body)

cases = json.load(open(sys.argv[1]))
ok = 0
for c in cases:
    es = call(9200, c)
    cz = call(9201, c)
    label = f"{c['method']} {c['path']} {json.dumps(c.get('body'))[:90]}"
    if es[0] == cz[0] and norm(es[1]) == norm(cz[1]):
        ok += 1
        print(f"MATCH {es[0]} {label}")
    else:
        print(f"DIFF  {label}")
        print(f"   es[{es[0]}]: {norm(es[1])[:400]}")
        print(f"   cz[{cz[0]}]: {norm(cz[1])[:400]}")
print(f"{ok}/{len(cases)} byte-identical")
