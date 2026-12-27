# Round 2: base64 edges, cookie printing, offset skipping, run validity boundaries, wrap, 64-bit details.
import sys, json
sys.path.insert(0, '.')
from rb import *
from es import req

IDX = 'zz-rb-err'
WRAP = 'zz-rb-wrap'
def setup():
    req('PUT', '/' + WRAP, {'settings': {'number_of_shards': 1, 'number_of_replicas': 0},
                           'mappings': {'properties': {'num': {'type': 'integer'}, 'big': {'type': 'long'}}}})
    docs = []
    for v in list(range(0, 21)) + list(range(65520, 65552)) + list(range(131065, 131080)):
        docs += [{'index': {}}, {'num': v, 'big': v}]
    for v in [2**32 + i for i in range(0, 12)]:
        docs += [{'index': {}}, {'big': v}]
    print(req('POST', '/%s/_bulk?refresh=true' % WRAP, docs, ndjson=True)[1]['errors'])

def q(idx, field, value, show=False):
    body = {'size': 200 if show else 0, 'track_total_hits': True, 'sort': [{field: 'asc'}],
            'query': {'bitmap_terms': {'field': field, 'value': value}}}
    st, r = req('POST', '/%s/_search' % idx, body)
    if st == 200:
        res = {'hits': r['hits']['total']['value']}
        if show: res['values'] = [h['_source'][field] for h in r['hits']['hits']]
        return st, res
    return st, r

V = raw32([arr(0, [5, 10])])
def hdr12346(n): return u32(12346) + u32(n)
def bucket(high, raw): return u32(high) + raw
B1 = raw32([arr(0, [1])])
b64V = b64(V)

CASES = [
  # (name, index, field, value, show)
  ('b64 single char A', IDX, 'num', 'A', False),
  ('b64 5 chars (len%4==1)', IDX, 'num', b64V[:5], False),
  ('b64 unpadded 27 chars + AA (len%4==1)', IDX, 'num', b64V.rstrip('=') + 'AA', False),
  ('b64 non-zero pad bits (B before =)', IDX, 'num', b64V[:-2] + 'B=', False),
  ('b64 one = of two needed', IDX, 'num', b64(V[:-1]).rstrip('=') + '=', False),
  ('b64 latin-1 char e9', IDX, 'num', b64V[:8] + '\u00e9' + b64V[8:], False),
  ('b64 euro sign', IDX, 'num', b64V[:8] + '\u20ac' + b64V[8:], False),
  ('b64 minus sign', IDX, 'num', b64V[:8] + '-' + b64V[8:], False),
  ('b64 only padding ==', IDX, 'num', '==', False),
  ('b64 4 chars A===', IDX, 'num', 'A===', False),
  ('cookie 0xFFFF303A', IDX, 'num', b64(u32(0xFFFF303A) + V[4:]), False),
  ('cookie 0x8000303A', IDX, 'num', b64(u32(0x8000303A) + V[4:]), False),
  ('12346 count 0x80000000', IDX, 'num', b64(hdr12346(0x80000000)), False),
  ('12346 count 0xFFFF0000', IDX, 'num', b64(hdr12346(0xFFFF0000)), False),
  ('12346 count 65536 header only', IDX, 'num', b64(hdr12346(65536) + b'\x00' * (4 * 65536)), False),
  ('12346 count 2 header, 1 offset', IDX, 'num', b64(hdr12346(2) + u16(0) + u16(0) + u16(1) + u16(0) + u32(0)), False),
  ('12346 count 2 header, offsets, no bodies', IDX, 'num', b64(hdr12346(2) + u16(0) + u16(0) + u16(1) + u16(0) + u32(0) + u32(0)), False),
  ('12347 n=4 header, no offsets', IDX, 'num', b64(u32(12347 | 3 << 16) + b'\x01' + b''.join(u16(k) + u16(0) for k in range(4))), False),
  ('12347 n=4 header, 2 offsets', IDX, 'num', b64(u32(12347 | 3 << 16) + b'\x01' + b''.join(u16(k) + u16(0) for k in range(4)) + u32(0) * 2), False),
  ('12347 n=3 header, no bodies', IDX, 'num', b64(u32(12347 | 2 << 16) + b'\x01' + b''.join(u16(k) + u16(0) for k in range(3))), False),
  # run validity boundaries
  ('run c1 r1 [(5,0)]', IDX, 'num', b64(raw32([run(0, [(5, 0)])])), False),
  ('run c2 r1 [(100,1)]', IDX, 'num', b64(raw32([run(0, [(100, 1)])])), False),
  ('run c2 r1 [(65534,1)]', IDX, 'num', b64(raw32([run(0, [(65534, 1)])])), False),
  ('run c3 r1 [(100,2)] tie', IDX, 'num', b64(raw32([run(0, [(100, 2)])])), False),
  ('run c4 r2 [(0,1),(10,1)]', IDX, 'num', b64(raw32([run(0, [(0, 1), (10, 1)])])), False),
  ('run c5 r2 [(0,1),(10,2)] tie', IDX, 'num', b64(raw32([run(0, [(0, 1), (10, 2)])])), False),
  ('run c2 r2 declared card 100', IDX, 'num', b64(raw32([run(0, [(0, 0), (10, 0)], card=100)])), False),
  ('run c3 r1 declared card 1', IDX, 'num', b64(raw32([run(0, [(100, 2)], card=1)])), False),
  ('run 2047 x len3 (c6141)', IDX, 'num', b64(raw32([run(0, [(4 * i, 2) for i in range(2047)])])), False),
  ('run 2048 x len3 (c6144)', IDX, 'num', b64(raw32([run(0, [(4 * i, 2) for i in range(2048)])])), False),
  ('run 2048 x len2 (c4096)', IDX, 'num', b64(raw32([run(0, [(3 * i, 1) for i in range(2048)])])), False),
  ('run 2047 x len2 + len3 (c4095? no c4095)', IDX, 'num', b64(raw32([run(0, [(0, 2)] + [(10 + 3 * i, 1) for i in range(2046)])])), False),
  ('run 2047 x len2 (c4094)', IDX, 'num', b64(raw32([run(0, [(3 * i, 1) for i in range(2047)])])), False),
  ('run 3000 x len10 (c30000)', IDX, 'num', b64(raw32([run(0, [(20 * i, 9) for i in range(3000)])])), False),
  ('array consecutive 0..4095 (non-canonical)', IDX, 'num', b64(raw32([arr(0, range(4096))])), False),
  ('array full key 0 + run key 1', IDX, 'num', b64(raw32([arr(0, range(100)), run(1, [(0, 9)])])), False),
  # wrap / values matched
  ('wrap run (65535,1)', WRAP, 'num', b64(raw32([run(0, [(65535, 1)])])), True),
  ('wrap run (65530,10)', WRAP, 'num', b64(raw32([run(0, [(65530, 10)])])), True),
  ('wrap run key1 (65530,10)', WRAP, 'num', b64(raw32([run(1, [(65530, 10)])])), True),
  ('run c4 r2 values', WRAP, 'num', b64(raw32([run(0, [(0, 1), (10, 1)])])), True),
  # 64-bit
  ('64 dup keys (1:{1}),(1:{7})', WRAP, 'big', b64(u64(2) + bucket(1, B1) + bucket(1, raw32([arr(0, [7])]))), True),
  ('64 dup keys (1:{7}),(1:{1})', WRAP, 'big', b64(u64(2) + bucket(1, raw32([arr(0, [7])])) + bucket(1, B1)), True),
  ('64 dup keys (1:{1}),(1:empty)', WRAP, 'big', b64(u64(2) + bucket(1, B1) + bucket(1, hdr12346(0))), True),
  ('64 unsorted keys values', WRAP, 'big', b64(u64(2) + bucket(1, B1) + bucket(0, raw32([arr(0, [5])]))), True),
  ('64 neg key with empty bitmap + bucket0', WRAP, 'big', b64(u64(2) + bucket(0, B1) + bucket(0x80000000, hdr12346(0))), True),
  ('64 count -1 + bucket bytes', WRAP, 'big', b64(u64(2**64 - 1) + bucket(0, B1)), False),
  ('64 count -2^32 (0xFFFFFFFF00000000)', WRAP, 'big', b64(u64(0xFFFFFFFF00000000)), False),
  ('64 count 1 high bits 1|2^40 nothing', WRAP, 'big', b64(u64(1 | 2**40) + bucket(0, B1)), False),
  ('64 inner count 65537', WRAP, 'big', b64(u64(1) + u32(0) + hdr12346(65537)), False),
  ('64 inner count 0xFFFFFFFF', WRAP, 'big', b64(u64(1) + u32(0) + hdr12346(0xFFFFFFFF)), False),
  ('64 inner cookie 0x0001303A', WRAP, 'big', b64(u64(1) + u32(0) + u32(0x0001303A) + V[4:]), False),
  ('64 inner 12347 n=4 truncated offsets', WRAP, 'big', b64(u64(1) + u32(0) + u32(12347 | 3 << 16) + b'\x01' + b''.join(u16(k) + u16(0) for k in range(4)) + u32(0)), False),
  ('64 inner 12346 bogus offsets', WRAP, 'big', b64(u64(1) + u32(0) + raw32([arr(0, [5, 10])], offsets=[0xFFFFFFFF])), True),
  ('64 inner array unsorted values', WRAP, 'big', b64(u64(1) + bucket(0, raw32([arr(0, [10, 5])]))), True),
  ('64 inner keys unsorted values', WRAP, 'big', b64(u64(1) + bucket(0, raw32([arr(1, [5]), arr(0, [10])]))), True),
  ('64 inner run overlapping values', WRAP, 'big', b64(u64(1) + bucket(0, raw32([run(0, [(0, 10), (5, 10)])]))), True),
  ('64 inner run wrap (65530,10)', WRAP, 'big', b64(u64(1) + bucket(0, raw32([run(0, [(65530, 10)])]))), True),
  ('64 inner dup keys', WRAP, 'big', b64(u64(1) + bucket(0, raw32([arr(0, [5]), arr(0, [10])]))), True),
  ('64 inner bitmap card mismatch values', WRAP, 'big', b64(u64(1) + bucket(0, raw32([(0, 'bitmap', set(range(5000)), 5001)]))), True),
  ('64 inner run zero runs + other', WRAP, 'big', b64(u64(1) + bucket(0, raw32([run(0, [], card=1), arr(1, [65520 - 65536 + 65536])]))), True),
  ('64 inner non-canonical run [(1,0),(5,0),(9,0)]', WRAP, 'big', b64(u64(1) + bucket(0, raw32([run(0, [(1, 0), (5, 0), (9, 0)])]))), True),
]

if __name__ == '__main__':
    if sys.argv[1] == 'setup': setup(); sys.exit()
    out = []
    for name, idx, field, val, show in CASES:
        st, body = q(idx, field, val, show)
        out.append({'case': name, 'index': idx, 'field': field, 'value': val if len(val) < 200 else val[:120] + '...(%d chars)' % len(val), 'status': st, 'response': body})
        if st == 200: print(name, '->', body); continue
        e = body['error']; sh = []
        y = e['failed_shards'][0]['reason'] if e.get('failed_shards') else e
        while y: sh.append((y.get('type'), y.get('reason'))); y = y.get('caused_by')
        print(name, '->', st, sh[2:] if len(sh) > 2 else sh)
    with open('err-round2.json', 'wb') as f: f.write(json.dumps(out, indent=1).encode())
