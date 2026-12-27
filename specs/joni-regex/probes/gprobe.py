# Grok and regex behaviour probe: runs each pattern through an ingest grok
# processor (field f) over the given texts, on the given node, and prints
# the captured fields in the order the response gives them, or the error.
# Usage: python gprobe.py <port> <cases-module>   (cases: a list CASES of
# (patterns, texts) or (patterns, texts, options) tuples; patterns: a
# string or a list; options: extra grok processor options)
import json, sys, urllib.request, importlib.util
port = sys.argv[1]
spec = importlib.util.spec_from_file_location("cases", sys.argv[2])
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)

def run(patterns, texts, options):
    if isinstance(patterns, str):
        patterns = [patterns]
    proc = {"field": "f", "patterns": patterns}
    proc.update(options)
    docs = [{"_source": {"f": t}} for t in texts]
    body = {"pipeline": {"processors": [{"grok": proc}]}, "docs": docs}
    req = urllib.request.Request(f"http://127.0.0.1:{port}/_ingest/pipeline/_simulate", data=json.dumps(body).encode(),
                                 headers={"Content-Type": "application/json"})
    try:
        r = json.load(urllib.request.urlopen(req))
    except urllib.error.HTTPError as e:
        err = json.loads(e.read().decode())
        return ["HTTP %d %s" % (e.code, json.dumps(err["error"].get("reason")))]
    out = []
    for t, d in zip(texts, r["docs"]):
        if "doc" in d:
            src = {k: v for k, v in d["doc"]["_source"].items() if k != "f"}
            extra = {k: v for k, v in d["doc"].get("_ingest", {}).items() if k != "timestamp"}
            out.append(json.dumps(t) + " -> " + json.dumps(src) + (" _ingest=" + json.dumps(extra) if extra else ""))
        else:
            e = d["error"]
            out.append(json.dumps(t) + " -> ERR " + e.get("type", "") + " " + json.dumps(e.get("reason")))
    return out

for case in mod.CASES:
    patterns, texts = case[0], case[1]
    options = case[2] if len(case) > 2 else {}
    print("PATTERN " + json.dumps(patterns) + (" OPTIONS " + json.dumps(options) if options else ""))
    for line in run(patterns, texts, options):
        print("  " + line)
