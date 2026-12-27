# Round 3: base64 ending rules, run-validity rule, max container count.
import sys, json
sys.path.insert(0, '.')
from rb import *
from es import req
from probe_err2 import q, V, hdr12346, b64V

IDX = 'zz-rb-err'
CASES = [
  ('b64 AA=B', 'num', 'AA=B'),
  ('b64 AAAA=', 'num', 'AAAA='),
  ('b64 AAA=A', 'num', 'AAA=A'),
  ('b64 AA==A', 'num', 'AA==A'),
  ('b64 AA==AAAA', 'num', 'AA==AAAA'),
  ('b64 ! (length 1)', 'num', '!'),
  ('b64 A! ', 'num', 'A!'),
  ('b64 AA=', 'num', 'AA='),
  ('b64 AAA', 'num', 'AAA'),
  ('b64 A=', 'num', 'A='),
  ('b64 illegal after padding AA==!', 'num', 'AA==!'),
  ('b64 V with trailing space', 'num', b64V + ' '),
  ('run [(0,0),(10,5)] c7 r2', 'num', b64(raw32([run(0, [(0, 0), (10, 5)])]))),
  ('run [(0,9),(20,0),(30,9)] c21 r3', 'num', b64(raw32([run(0, [(0, 9), (20, 0), (30, 9)])]))),
  ('run 1000 singletons + 1 run 3000', 'num', b64(raw32([run(0, [(2 * i, 0) for i in range(1000)] + [(3000, 2999)])]))),
  ('run 2047 runs: 2046 singletons + run 5000', 'num', b64(raw32([run(0, [(2 * i, 0) for i in range(2046)] + [(5000, 4999)])]))),
  ('run 2048 x len20 (c40960)', 'num', b64(raw32([run(0, [(30 * i, 19) for i in range(2048)])]))),
  ('run (65535,0) c1', 'num', b64(raw32([run(0, [(65535, 0)])]))),
  ('run (65535,65535) wrap full', 'num', b64(raw32([run(0, [(65535, 65535)])]))),
  ('run (65000,1000) wrap, then run (10,5)?? unsorted', 'num', b64(raw32([run(0, [(10, 5), (65000, 1000)])]))),
  ('65536 containers (key 0xFFFF present)', 'num', b64(hdr12346(65536) + b''.join(u16(k) + u16(0) for k in range(65536)) + b''.join(u32(8 + 8 * 65536 + 2 * k) for k in range(65536)) + b'\x00\x00' * 65536)),
  ('32768 containers (all keys < 0x8000)', 'num', b64(hdr12346(32768) + b''.join(u16(k) + u16(0) for k in range(32768)) + b''.join(u32(0) for k in range(32768)) + b'\x00\x00' * 32768)),
  ('64 inner run zero runs + other (full chain)', 'big', b64(u64(1) + u32(0) + raw32([run(0, [], card=1), arr(1, [0])]))),
  ('64 inner run zero runs alone', 'big', b64(u64(1) + u32(0) + raw32([run(0, [], card=1)]))),
  ('64 inner empty array?? 12346 count1 card field 0 means 1', 'big', b64(u64(1) + u32(0) + raw32([arr(0, [3])]))),
]
if __name__ == '__main__':
    out = []
    for name, field, val in CASES:
        st, body = q(IDX, field, val, False)
        out.append({'case': name, 'index': IDX, 'field': field, 'value': val if len(val) < 200 else val[:120] + '...(%d chars)' % len(val), 'status': st, 'response': body})
        if st == 200: print(name, '->', body); continue
        e = body['error']; sh = []
        y = e['failed_shards'][0]['reason'] if e.get('failed_shards') else e
        while y: sh.append((y.get('type'), y.get('reason'))); y = y.get('caused_by')
        print(name, '->', st, sh)
    with open('err-round3.json', 'wb') as f: f.write(json.dumps(out, indent=1).encode())
