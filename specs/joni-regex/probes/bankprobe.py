# Compiles every built-in grok pattern (%{NAME}) of both ECS modes on the
# given node and prints "mode name: ok" or the error message.
import json, sys, urllib.request
port = sys.argv[1]
def get(path):
    return json.load(urllib.request.urlopen(f"http://127.0.0.1:{port}{path}"))
for mode in ("disabled", "v1"):
    names = list(get(f"/_ingest/processor/grok?ecs_compatibility={mode}")["patterns"])
    for name in names:
        body = {"pipeline": {"processors": [{"grok": {"field": "f", "patterns": ["%{" + name + "}"], "ecs_compatibility": mode}}]},
                "docs": [{"_source": {"f": "x"}}]}
        req = urllib.request.Request(f"http://127.0.0.1:{port}/_ingest/pipeline/_simulate", data=json.dumps(body).encode(),
                                     headers={"Content-Type": "application/json"})
        try:
            urllib.request.urlopen(req).read()
            print(mode, name + ": ok")
        except urllib.error.HTTPError as e:
            print(mode, name + ": " + json.loads(e.read().decode())["error"]["reason"])
