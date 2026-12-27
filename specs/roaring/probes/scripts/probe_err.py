# bitmap_terms decoding failures on integer and long fields.
import sys, json, struct
sys.path.insert(0, '.')
from rb import *
from es import req

IDX = 'zz-rb-err'
def setup():
    req('PUT', '/' + IDX, {'settings': {'number_of_shards': 1, 'number_of_replicas': 0},
                          'mappings': {'properties': {'num': {'type': 'integer'}, 'big': {'type': 'long'}}}})
    docs = []
    ints = [0, 1, 2, 5, 10, 11, 12, 15, 20, 65535, 65536, 65537, 131072, 2147483647]
    longs = [0, 1, 5, 10, 2**32, 2**32 + 1, 2**32 + 2, 2**33 + 1, 2**40, 2**63 - 1]
    for v in ints: docs += [{'index': {}}, {'num': v}]
    for v in longs: docs += [{'index': {}}, {'big': v}]
    print(req('POST', '/%s/_bulk?refresh=true' % IDX, docs, ndjson=True)[0])

def q(field, value):
    st, body = req('POST', '/%s/_search' % IDX, {'size': 0, 'track_total_hits': True,
                                                 'query': {'bitmap_terms': {'field': field, 'value': value}}})
    if st == 200:
        return st, {'hits': body['hits']['total']['value']}
    return st, body

V = raw32([arr(0, [5, 10])])
VR = raw32([run(0, [(10, 2)])])
def hdr12346(n): return u32(12346) + u32(n)

INT = [
  ('valid {5,10}', b64(V)),
  ('valid run {10..12} cookie 12347', b64(VR)),
  ('not base64', 'this is not base64!!'),
  ('missing padding', b64(V).rstrip('=')),
  ('extra padding', b64(V) + '='),
  ('padding in the middle', 'OjAA=AAEAAAAAAAEAEAAAAAUACgA='),
  ('url-safe alphabet', b64(raw32([arr(0, [5]), arr(0xFFFF, [0xFFFF])])).replace('/', '_').replace('+', '-')),
  ('embedded space', b64(V)[:8] + ' ' + b64(V)[8:]),
  ('embedded newline', b64(V)[:8] + '\n' + b64(V)[8:]),
  ('lone trailing char (length%4==1)', b64(V).rstrip('=') + 'A'),
  ('empty string', ''),
  ('1 byte', b64(b'\x3a')),
  ('2 bytes of cookie', b64(b'\x3a\x30')),
  ('cookie 12346 only', b64(u32(12346))),
  ('cookie 12346 + 3 count bytes', b64(u32(12346) + b'\x01\x00\x00')),
  ('cookie 12346 count 0 (empty)', b64(hdr12346(0))),
  ('cookie 12346 count 0 + trailing', b64(hdr12346(0) + b'\x01\x02')),
  ('cookie 12346 count 1, no header', b64(hdr12346(1))),
  ('cookie 12346 count 1, header, no offsets', b64(hdr12346(1) + u16(0) + u16(1))),
  ('cookie 12346 count 1, header+offset, no body', b64(hdr12346(1) + u16(0) + u16(1) + u32(16))),
  ('cookie 12346 array card 2, 1 value present', b64(V[:-2])),
  ('cookie 12346 count 65536 (truncated)', b64(hdr12346(65536))),
  ('cookie 12346 count 65537', b64(hdr12346(65537))),
  ('cookie 12346 count 2^31-1', b64(hdr12346(2**31 - 1))),
  ('cookie 12346 count 0xFFFFFFFF', b64(hdr12346(0xFFFFFFFF))),
  ('cookie zero', b64(u32(0) + V[4:])),
  ('cookie 12345', b64(u32(12345) + V[4:])),
  ('cookie 12346 with high16=1', b64(u32(12346 | 1 << 16) + V[4:])),
  ('cookie 12347 only (n=1, no flags)', b64(u32(12347))),
  ('cookie 12347 n=1 flags, no header', b64(u32(12347) + b'\x01')),
  ('cookie 12347 run container truncated runs', b64(VR[:-2])),
  ('cookie 12347 run count only', b64(VR[:-4])),
  ('cookie 12347 n=1 no run flag (array {5,10})', b64(u32(12347) + b'\x00' + u16(0) + u16(1) + u16(5) + u16(10))),
  ('cookie 12347 extra flag bits beyond n', b64(u32(12347) + b'\xff' + VR[5:])),
  ('cookie 12347 n=65536 truncated', b64(u32(12347 | 0xFFFF << 16))),
  ('bogus offsets (12346)', b64(raw32([arr(0, [5, 10])], offsets=[0]))),
  ('bogus offsets (12346, 0xFFFFFFFF)', b64(raw32([arr(0, [5, 10])], offsets=[0xFFFFFFFF]))),
  ('bogus offsets (12347, 4 containers)', b64(raw32([run(0, [(1, 1)]), arr(1, [1]), arr(2, [1]), arr(3, [1])], offsets=[0, 0, 0, 0]))),
  ('keys unsorted', b64(raw32([arr(1, [5]), arr(0, [10])]))),
  ('keys duplicate', b64(raw32([arr(0, [5]), arr(0, [10])]))),
  ('array unsorted', b64(raw32([arr(0, [10, 5])]))),
  ('array duplicate', b64(raw32([arr(0, [5, 5])]))),
  ('array value 65535', b64(raw32([arr(0, [65535])]))),
  ('run overlapping', b64(raw32([run(0, [(0, 10), (5, 10)])]))),
  ('run unsorted', b64(raw32([run(0, [(20, 0), (0, 0)])]))),
  ('run adjacent (touching)', b64(raw32([run(0, [(0, 4), (5, 4)])]))),
  ('run duplicate', b64(raw32([run(0, [(5, 0), (5, 0)])]))),
  ('run past 65535 (65535,len 2)', b64(raw32([run(0, [(65535, 1)])]))),
  ('run past 65535 (65530,len 11)', b64(raw32([run(0, [(65530, 10)])]))),
  ('run ending at 65535', b64(raw32([run(0, [(65530, 5)])]))),
  ('run full 0..65535', b64(raw32([run(0, [(0, 65535)])]))),
  ('run zero runs', b64(raw32([run(0, [], card=1)]))),
  ('run card mismatch (declared 5, actual 10)', b64(raw32([run(0, [(0, 9)], card=5)]))),
  ('run card mismatch (declared 20, actual 10)', b64(raw32([run(0, [(0, 9)], card=20)]))),
  ('run non-canonical (better as array)', b64(raw32([run(0, [(1, 0), (5, 0), (9, 0)])]))),
  ('run 2048 runs', b64(raw32([run(0, [(4 * i, 0) for i in range(2048)])]))),
  ('bitmap card mismatch (declared 5001, actual 5000)', b64(raw32([(0, 'bitmap', set(range(5000)), 5001)]))),
  ('bitmap card mismatch (declared 4999+2=5001 low)', b64(raw32([(0, 'bitmap', set(range(5002)), 5001)]))),
  ('bitmap declared 5000, actual 100', b64(raw32([(0, 'bitmap', set(range(100)), 5000)]))),
  ('bitmap declared 5000, actual 5000 (valid)', b64(raw32([bm(0, range(5000))]))),
  ('bitmap truncated', b64(raw32([bm(0, range(5000))])[:-100])),
  ('array-shaped body, declared card 5000 (10000 bytes)', b64(hdr12346(1) + u16(0) + u16(4999) + u32(16) + b''.join(u16(i) for i in range(5000)))),
  ('trailing bytes after valid (12346)', b64(V + b'\xff\xff\xff')),
  ('trailing bytes after valid (12347)', b64(VR + b'\x00')),
  ('negative {5, 2^31}', b64(raw32([arr(0, [5]), arr(0x8000, [0])]))),
  ('negative {-1}', b64(raw32([arr(0xFFFF, [0xFFFF])]))),
  ('max int {2^31-1}', b64(raw32([arr(0x7FFF, [0xFFFF])]))),
]

def bucket(high, raw): return u32(high) + raw
B1 = raw32([arr(0, [1])])
LONG = [
  ('valid {1, 2^32+1}', b64(u64(2) + bucket(0, B1) + bucket(1, B1))),
  ('not base64', 'this is not base64!!'),
  ('empty string', ''),
  ('7 bytes', b64(b'\x00' * 7)),
  ('count 0 (empty)', b64(u64(0))),
  ('count 0 + trailing', b64(u64(0) + b'\x00')),
  ('count -1', b64(u64(2**64 - 1))),
  ('count 2^63', b64(u64(2**63))),
  ('count 2^32', b64(u64(2**32))),
  ('count 2^32+1 with 1 bucket', b64(u64(2**32 + 1) + bucket(0, B1))),
  ('count 2^31', b64(u64(2**31))),
  ('count 2, 1 bucket present', b64(u64(2) + bucket(0, B1))),
  ('count 1, key only', b64(u64(1) + u32(0))),
  ('count 1, key + 2 bytes', b64(u64(1) + u32(0) + b'\x3a\x30')),
  ('count 1, bucket truncated', b64(u64(1) + bucket(0, B1)[:-1])),
  ('empty bucket only', b64(u64(1) + bucket(5, u32(12346) + u32(0)))),
  ('empty bucket among others', b64(u64(3) + bucket(0, B1) + bucket(1, u32(12346) + u32(0)) + bucket(2, B1))),
  ('high keys unsorted (1 then 0)', b64(u64(2) + bucket(1, B1) + bucket(0, raw32([arr(0, [5])])))),
  ('high keys duplicate (1:{1}, 1:{2})', b64(u64(2) + bucket(1, B1) + bucket(1, raw32([arr(0, [2])])))),
  ('trailing bytes', b64(u64(1) + bucket(0, B1) + b'\xff\xff\xff')),
  ('inner bad cookie', b64(u64(1) + u32(0) + u32(0) + B1[4:])),
  ('inner array unsorted', b64(u64(1) + bucket(0, raw32([arr(0, [10, 5])])))),
  ('inner keys unsorted', b64(u64(1) + bucket(0, raw32([arr(1, [5]), arr(0, [10])])))),
  ('inner run overlapping', b64(u64(1) + bucket(0, raw32([run(0, [(0, 10), (5, 10)])])))),
  ('inner bitmap card mismatch', b64(u64(1) + bucket(0, raw32([(0, 'bitmap', set(range(5000)), 5001)])))),
  ('inner run zero runs', b64(u64(1) + bucket(0, raw32([run(0, [], card=1)])))),
  ('high key 0x80000000 (negative)', b64(u64(1) + bucket(0x80000000, B1))),
  ('high key 0xFFFFFFFF + 0', b64(u64(2) + bucket(0, B1) + bucket(0xFFFFFFFF, B1))),
  ('32-bit bitmap sent to long', b64(V)),
  ('low key values with sign bit in bucket 0 (2^31)', b64(u64(1) + bucket(0, raw32([arr(0x8000, [0])])))),
]

if __name__ == '__main__':
    which = sys.argv[1]
    if which == 'setup': setup(); sys.exit()
    cases = INT if which == 'int' else LONG
    field = 'num' if which == 'int' else 'big'
    out = []
    for name, val in cases:
        st, body = q(field, val)
        out.append({'case': name, 'field': field, 'value': val if len(val) < 200 else val[:120] + '...(%d chars)' % len(val), 'status': st, 'response': body})
    with open('err-%s.json' % which, 'wb') as f:
        f.write(json.dumps(out, indent=1).encode())
    for o in out:
        r = o['response']
        if o['status'] == 200: print(o['case'], '->', 200, r); continue
        e = r['error']; chain = []
        x = e
        while x: chain.append((x.get('type'), x.get('reason'))); x = x.get('caused_by')
        fs = e.get('failed_shards') or []
        sh = []
        for f_ in fs:
            y = f_['reason']
            while y: sh.append((y.get('type'), y.get('reason'))); y = y.get('caused_by')
        print(o['case'], '->', o['status'], chain, '| shard:', sh)
