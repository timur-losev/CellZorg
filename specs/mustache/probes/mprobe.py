# Mustache behaviour probe: renders each template through an ingest set
# processor (text/plain) against one document, on the given node.
import json, sys, urllib.request
port = sys.argv[1]
DOC = {"s": "str", "e": "", "z": 0, "n": None, "t": True, "f": False, "i": 7, "d": 1.5, "big": 10000000000,
       "l": ["a", "b", "c"], "el": [], "m": {"x": 1, "y": "two"}, "em": {}, "lm": [{"k": 1}, {"k": 2}],
       "ll": [[1, 2], [3]], "nested": {"a": {"b": "deep"}}, "dotted.key": "flat", "q": "a\"b<c>&d", "nl": "x\ny",
       "ln": [1, None, 3]}
CASES = [
 "{{s}}", "{{{s}}}", "{{&s}}", "{{ s }}", "{{n}}", "{{t}}", "{{i}}", "{{d}}", "{{big}}", "{{l}}", "{{m}}", "{{em}}", "{{el}}", "{{lm}}", "{{ll}}",
 "{{q}}", "{{{q}}}", "{{nl}}", "{{l.0}}", "{{l.size}}", "{{l.9}}", "{{m.x}}", "{{nested.a.b}}", "{{dotted.key}}", "{{missing}}", "{{missing.x}}",
 "{{#s}}T{{/s}}", "{{#e}}T{{/e}}", "{{#z}}T{{/z}}", "{{#n}}T{{/n}}", "{{#t}}T{{/t}}", "{{#f}}T{{/f}}", "{{#i}}T{{/i}}", "{{#el}}T{{/el}}", "{{#em}}T{{/em}}", "{{#missing}}T{{/missing}}",
 "{{^s}}T{{/s}}", "{{^e}}T{{/e}}", "{{^z}}T{{/z}}", "{{^n}}T{{/n}}", "{{^t}}T{{/t}}", "{{^f}}T{{/f}}", "{{^el}}T{{/el}}", "{{^em}}T{{/em}}", "{{^missing}}T{{/missing}}", "{{^l}}T{{/l}}",
 "{{#l}}[{{.}}]{{/l}}", "{{#lm}}[{{k}}]{{/lm}}", "{{#m}}[{{x}}|{{y}}|{{s}}]{{/m}}", "{{#s}}[{{.}}]{{/s}}", "{{#t}}[{{.}}]{{/t}}", "{{#i}}[{{.}}]{{/i}}", "{{#ll}}<{{#.}}{{.}},{{/.}}>{{/ll}}", "{{#ln}}[{{.}}]{{/ln}}",
 "{{#l}}{{-first}}{{-last}}{{-index}}{{/l}}", "{{.}}", "{{#nested}}{{a.b}}{{/nested}}", "{{#nested.a}}{{b}}{{/nested.a}}", "{{#m}}{{#nested}}{{x}}{{/nested}}{{/m}}",
 "a{{! comment }}b", "{{=<% %>=}}<%s%> {{s}}", "{{=<% %>=}}<%s%><%={{ }}=%>{{s}}", "x\n{{#t}}\ny\n{{/t}}\nz", "x\n  {{! c }}  \nz", "x\n{{^f}}\ny\n{{/f}}\n", " {{#t}} \nA\n {{/t}} \n",
 "{{#toJson}}m{{/toJson}}", "{{#toJson}}l{{/toJson}}", "{{#toJson}}s{{/toJson}}", "{{#toJson}}missing{{/toJson}}", "{{#toJson}}lm{{/toJson}}", "{{#toJson}}i{{/toJson}}",
 "{{#join}}l{{/join}}", "{{#join delimiter=' | '}}l{{/join delimiter=' | '}}", "{{#join}}s{{/join}}", "{{#join}}missing{{/join}}", "{{#join}}lm{{/join}}",
 "{{#url}}{{q}} x{{/url}}", "{{#url}}a b{{/url}}", "{{#JOIN}}l{{/JOIN}}", "{{#ToJson}}m{{/ToJson}}",
 "{{?t}}Y{{/t}}", "{{$b}}D{{/b}}", "{{%x}}", "{{#s}}{{/s}}",
 "{{a b}}", "{{ #t }}x{{ /t }}", "{{# t }}x{{/ t }}", "{{=| |=}}|s| {{s}}", "{{=| |=}}|{s}|", "{{=| |=}}|&s|", "{{#l}}{{l.size}}{{/l}}", "{{#lm}}{{s}}{{/lm}}", "{{#t}}{{#f}}x{{/f}}{{^f}}y{{/f}}{{/t}}",
 "{{#l.size}}{{.}}{{/l.size}}", "{{#m.x}}{{.}}{{/m.x}}", "{{#d}}{{.}}{{/d}}", "{{#ln.1}}A{{/ln.1}}", "a\r\n{{#t}}\r\nb\r\n{{/t}}\r\n", "{{#t}}\n{{/t}}", "\t{{#t}}\n", " {{! c }}\n x {{! c }} \n",
 "{{#toJson}}  m  {{/toJson}}", "{{#toJson}}\nm\n{{/toJson}}", "{{#join}}el{{/join}}", "{{#join}}ln{{/join}}", "{{#join}}m{{/join}}", "{{#toJson}}ln{{/toJson}}", "{{#toJson}}nested{{/toJson}}", "{{#toJson}}t{{/toJson}}", "{{#toJson}}n{{/toJson}}",
 "{{#url}}{{#join}}l{{/join}}{{/url}}", "{{#url}}{{/url}}", "{{#url}}{{missing}}{{/url}}", "{{^toJson}}x{{/toJson}}", "{{#toJson}}m{{/toJSON}}",
 # errors
 "{{s", "{{{s}}", "{{#s}}x", "{{#s}}x{{/t}}", "{{/s}}", "{{>p}}", "{{#toJson}}a b{{/toJson}}", "{{#toJson}}{{s}}{{/toJson}}", "{{#toJson}}{{/toJson}}", "{{#toJson}}m{{l}}{{/toJson}}", "{{#join delimiter='x}}l{{/join delimiter='x}}", "{{=<%>=}}", "{{}}", "{{ }}", "{{#}}x{{/}}", "{{{s}}}}", "{{&}}", "a\n{{s\nb",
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
