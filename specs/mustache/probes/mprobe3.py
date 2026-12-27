# Mustache behaviour probe: renders each template through an ingest set
# processor (text/plain) against one document, on the given node.
import json, sys, urllib.request
port = sys.argv[1]
DOC = {"s": "str", "e": "", "z": 0, "n": None, "t": True, "f": False, "i": 7, "d": 1.5, "big": 10000000000,
       "l": ["a", "b", "c"], "el": [], "m": {"x": 1, "y": "two"}, "em": {}, "lm": [{"k": 1}, {"k": 2}],
       "ll": [[1, 2], [3]], "nested": {"a": {"b": "deep"}}, "dotted.key": "flat", "q": "a\"b<c>&d", "nl": "x\ny",
       "ln": [1, None, 3], "ws": " ", "zs": "0", "fs": "false", "dz": 0.0}
CASES = [
 "{{#t}}  {{/t}}", "x{{#t}}  {{/t}}", "{{#t}} {{s}} {{/t}}", "{{#t}}\n  {{/t}}", "{{#t}}\n  {{/t}}x", "a\n  {{#t}}\n  b\n  {{/t}}\n  c", "  {{#t}}b{{/t}}\n", "  {{#t}}\nb{{/t}}  \nc",
 "{{#t}}{{#t}}\nx\n{{/t}}\n{{/t}}\n", "{{#t}}\n{{#t}}\nx\n{{/t}}\n{{/t}}\n", " {{^f}}\n x\n {{/f}}\n", "\t{{#t}}\t\nx\n\t{{/t}}\t\ny", "{{#t}}\r\nx\r\n{{/t}}\r\n",
 "{{#t}}x{{/t}}\n{{#t}}y{{/t}}\n", "{{s}} {{#t}}\nx\n{{/t}}\n", "{{#t}} \n{{s}}\n{{/t}}", "{{! c }}{{#t}}\nx{{/t}}", "{{#t}}\n{{! c }}\n{{/t}}", "{{#t}}\n{{=<% %>=}}\n<%/t%>",
 "{{#s}}\n\nx", "{{#s}}\nx\n", "{{#t}}\n{{#s}}\nx\n{{/t}}", "{{#ln}}A{{/ln}}", "{{#ln}}{{s}}{{/ln}}", "{{#ln}}{{#t}}B{{/t}}{{/ln}}", "{{#ln}}{{^.}}N{{/.}}{{/ln}}",
 "{{<p}}x{{/p}}", "{{?l}}x{{/l}}", "{{?el}}x{{/el}}", "{{?l}}{{.}}{{/l}}", "{{$b}}{{s}}{{/b}}", "{{%x}}y", "{{% x }}y",
 "{{#toJson}}\nm{{/toJson}}", "{{#toJson}}m\n{{/toJson}}", "{{#join}}\nl\n{{/join}}",
 "{{=<% %>=}}<%#t%>\nx<%/t%>", "{{=<% %>=}}<%{s}%>", "{{=[[ ]]=}}[[{s}]]", "{{=[[ ]]=}}[[s]]",
]
for c in CASES:
    body = {"pipeline": {"processors": [{"set": {"field": "out", "value": c, "media_type": "text/plain"}}]}, "docs": [{"_source": DOC}]}
    req = urllib.request.Request(f"http://127.0.0.1:{port}/_ingest/pipeline/_simulate", data=json.dumps(body).encode(), headers={"Content-Type": "application/json"})
    try:
        r = json.load(urllib.request.urlopen(req))
        d = r["docs"][0]
        out = d["doc"]["_source"].get("out", "<absent>") if "doc" in d else "DOCERR " + json.dumps(d["error"])
    except urllib.error.HTTPError as e:
        out = "HTTP %d %s" % (e.code, e.read().decode()[:600])
    print(json.dumps(c), "=>", json.dumps(out) if not out.startswith(("HTTP", "DOCERR")) else out)
