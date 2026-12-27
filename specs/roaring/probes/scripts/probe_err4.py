# Round 4: 64-bit inner cookie with fewer than 4 bytes left; partial inner reads.
import sys, json
sys.path.insert(0, '.')
from rb import *
from es import req
IDX = 'zz-rb-x'
def chain(resp):
    e = resp['error']; fs = e.get('failed_shards') or []
    y = fs[0]['reason'] if fs else e; out = []
    while y: out.append([y.get('type'), y.get('reason')]); y = y.get('caused_by')
    return out
CASES = [
  ('64 key + 1 byte', b64(u64(1) + u32(0) + b'\x3a')),
  ('64 key + 3 bytes 3a 30 00', b64(u64(1) + u32(0) + b'\x3a\x30\x00')),
  ('64 key + 3 bytes 00 0a 00', b64(u64(1) + u32(0) + b'\x00\x0a\x00')),
  ('64 key + 2 bytes 00 0a', b64(u64(1) + u32(0) + b'\x00\x0a')),
  ('64 key + 3 bytes 3b 30 00', b64(u64(1) + u32(0) + b'\x3b\x30\x00')),
  ('64 key + 12346 + 3 count bytes', b64(u64(1) + u32(0) + u32(12346) + b'\x01\x00\x00')),
  ('64 key + 12346 n=1 + 3 header bytes', b64(u64(1) + u32(0) + u32(12346) + u32(1) + b'\x00\x00\x00')),
  ('64 yaml 32-bit sent to long', 'OzAAAAEAAAoAAQAFAAoA'),
  ('64 key + 4 bytes 00 0a 00 00', b64(u64(1) + u32(0) + b'\x00\x0a\x00\x00')),
]
if __name__ == '__main__':
    req('PUT', '/' + IDX, {'settings': {'number_of_shards': 1, 'number_of_replicas': 0}, 'mappings': {'properties': {'big': {'type': 'long'}}}})
    req('POST', '/%s/_doc?refresh=true' % IDX, {'big': 1})
    out = []
    for name, val in CASES:
        st, r = req('POST', '/%s/_search' % IDX, {'size': 0, 'query': {'bitmap_terms': {'field': 'big', 'value': val}}})
        rec = {'round': 4, 'case': name, 'index': IDX, 'field': 'big', 'value': val, 'status': st}
        if st == 200: rec['hits'] = r['hits']['total']['value']
        else: rec['shard_failure_chain'] = chain(r)
        out.append(rec); print(name, st, rec.get('shard_failure_chain', rec.get('hits'))[-1:] if st != 200 else rec['hits'])
    print(req('DELETE', '/' + IDX))
    open('err-round4.jsonl', 'wb').write(b''.join((json.dumps(o) + '\n').encode() for o in out))
