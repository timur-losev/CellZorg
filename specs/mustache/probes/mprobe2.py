# Mustache behaviour probe: renders each template through an ingest set
# processor (text/plain) against one document, on the given node.
import json, sys, urllib.request
port = sys.argv[1]
DOC = {"s": "str", "e": "", "z": 0, "n": None, "t": True, "f": False, "i": 7, "d": 1.5, "big": 10000000000,
       "l": ["a", "b", "c"], "el": [], "m": {"x": 1, "y": "two"}, "em": {}, "lm": [{"k": 1}, {"k": 2}],
       "ll": [[1, 2], [3]], "nested": {"a": {"b": "deep"}}, "dotted.key": "flat", "q": "a\"b<c>&d", "nl": "x\ny",
       "ln": [1, None, 3], "ws": " ", "zs": "0", "fs": "false", "dz": 0.0}
CASES = [
 "a {{#t}}\nb{{/t}}", "{{#t}}x\n{{/t}}", "{{#t}} x\n{{/t}}", "{{=<% %>=}}\n<%s%>", "x\n{{=<% %>=}}\n<%s%>", "{{#t}}  \t\n{{/t}}", "{{#t}}\n\n{{/t}}", "{{s}}\n", "{{#t}}\r{{/t}}",
 "x {{/t}}", "{{#t}}\nA{{/t}}\n", "{{#t}}A\n{{/t}}\nB", "{{#t}}A{{/t}} \nB", "{{^f}} \n{{/f}}", "{{#l}}\n{{.}}\n{{/l}}\n", "{{! c }}\nx", "{{>p}}",
 "{{{s}}x", "{{{s}}xyz", "ab{{{s}}x", "a\nb{{{s}}x", "{{{s}", "{{{s", "{{&s", "{{#s", "{{s}", "{{#t}}\n\n{{/u}}", "a\n\n{{#s}}x", "{{/s}}\n", "\n\n{{/s}}", "{{=<% %>=}}<%s", "{{=<% %>=}}<%{s%>", "{{=<% %>=}}<%{s}%>",
 "{{={{ }}=}}{{s}}", "{{= <% %> =}}<%s%>", "{{=<%  %>=}}<%s%>", "{{=<% %>}}<%s%>", "{{=a=}}", "{{=<% %> x=}}",
 "{{ s}}", "{{s }}", "{{&  s }}", "{{{ s }}}", "{{# t}}x{{/t}}", "{{#t}}x{{/ t}}", "{{#t }}x{{/t}}", "{{#join  }}l{{/join  }}", "{{# join}}l{{/ join}}",
 "{{#e}}{{/e}}{{^e}}E{{/e}}", "{{#ws}}W{{/ws}}", "{{#zs}}Z{{/zs}}", "{{#fs}}F{{/fs}}", "{{#dz}}D{{/dz}}", "{{#m}}{{.}}{{/m}}", "{{#em}}[{{.}}]{{/em}}", "{{#l}}{{#.}}x{{/.}}{{/l}}", "{{#lm}}{{.}}{{/lm}}",
 "{{#t}}{{.}}{{/t}}", "{{#nested}}{{.}}{{/nested}}", "{{#s}}{{s.length}}{{/s}}", "{{s.length}}", "{{s.0}}", "{{m.size}}", "{{l.-1}}", "{{l.01}}", "{{l.+1}}", "{{l.1.}}", "{{l..1}}", "{{.s}}", "{{s.}}", "{{l.size.x}}",
 "{{#toJson}}dotted.key{{/toJson}}", "{{#toJson}}nested.a{{/toJson}}", "{{#toJson}}l.0{{/toJson}}", "{{#toJson}}em{{/toJson}}", "{{#toJson}}el{{/toJson}}", "{{#toJson}}ll{{/toJson}}", "{{#toJson}}d{{/toJson}}", "{{#toJson}}big{{/toJson}}", "{{#toJson}}q{{/toJson}}",
 "{{#join}}ll{{/join}}", "{{#join}}l.0{{/join}}", "{{#join delimiter=''}}l{{/join delimiter=''}}", "{{#join delimiter='a'b'}}l{{/join delimiter='a'b'}}", "{{#join delimiter=' '}}l{{/join}}", "{{#join}}{{l}}{{/join}}", "{{#url}}{{#toJson}}m{{/toJson}}{{/url}}", "{{#url}}é~!*'(){{/url}}",
 "{{#toJson}}m{{/toJson}}{{#toJson}}m{{/toJson}}", "{{#t}}{{#toJson}}m{{/toJson}}{{/t}}", "{{#m}}{{#toJson}}x{{/toJson}}{{/m}}", "{{#lm}}{{#toJson}}k{{/toJson}}{{/lm}}", "{{#l}}{{#toJson}}.{{/toJson}}{{/l}}",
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
