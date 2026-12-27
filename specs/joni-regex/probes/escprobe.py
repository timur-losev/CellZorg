"""Black-box probe (behavior.md §8): which escapes the grok regex engine
warns about. Compiles a runtime field script calling grok('\\c') and
grok('[\\c]') for every printable ASCII character c on a reference node
and prints the innermost cause of each refusal."""
import json
import urllib.request

H = 'http://127.0.0.1:9250'


def req(method, path, body=None):
    data = json.dumps(body).encode() if body is not None else None
    r = urllib.request.Request(H + path, method=method, data=data, headers={'Content-Type': 'application/json'})
    try:
        with urllib.request.urlopen(r, timeout=8) as f:
            return f.status, json.loads(f.read())
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read())


for code in range(33, 127):
    c = chr(code)
    for where, pattern in (('top', '\\' + c), ('class', '[\\' + c + ']')):
        literal = pattern.replace('\\', '\\\\').replace("'", "\\'")
        source = "emit(grok('" + literal + "').extract('x')?.a)"
        status, body = req('PUT', '/zz-esc1', {'mappings': {'runtime': {'r': {'type': 'keyword', 'script': {'source': source}}}}})
        if status == 200:
            result = 'ok'
        else:
            cause = body['error'].get('caused_by', {})
            while 'caused_by' in cause:
                cause = cause['caused_by']
            result = cause.get('type', '?') + ': ' + cause.get('reason', '')
        req('DELETE', '/zz-esc1')
        if result != 'ok':
            print(where, repr(c), result, flush=True)
