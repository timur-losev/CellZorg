import json, urllib.request
BASE = 'http://127.0.0.1:9250'
def req(method, path, body=None, ndjson=False):
    data = None; hdr = {'Accept': 'application/json'}
    if body is not None:
        if ndjson:
            data = (''.join(json.dumps(x) + '\n' for x in body)).encode(); hdr['Content-Type'] = 'application/x-ndjson'
        else:
            data = json.dumps(body).encode(); hdr['Content-Type'] = 'application/json'
    r = urllib.request.Request(BASE + path, data=data, method=method, headers=hdr)
    try:
        with urllib.request.urlopen(r) as resp:
            return resp.status, json.loads(resp.read() or b'null')
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read() or b'null')
