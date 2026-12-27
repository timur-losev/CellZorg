# Research helper: build raw 32-bit / 64-bit Roaring byte strings from the public spec,
# and decode them for inspection. Scratch only.
import struct, base64

def u16(x): return struct.pack('<H', x)
def u32(x): return struct.pack('<I', x)
def u64(x): return struct.pack('<Q', x)
def b64(b): return base64.b64encode(b).decode()

def runs_of(vals):
    vals = sorted(vals); out = []
    for v in vals:
        if out and out[-1][1] + 1 == v: out[-1][1] = v
        else: out.append([v, v])
    return out

def raw32(conts, cookie=None, offsets=None):
    """conts: list of (key, kind, payload, card) where kind in 'array','bitmap','run'.
    payload: list of values (array), set (bitmap), list of (start,lenm1) (run). card: declared cardinality."""
    n = len(conts)
    hasrun = any(c[1] == 'run' for c in conts)
    if cookie is None: cookie = 12347 if hasrun else 12346
    out = b''
    if cookie == 12346:
        out += u32(12346) + u32(n)
    else:
        out += u32(cookie | ((n - 1) << 16))
        flags = bytearray((n + 7) // 8)
        for i, c in enumerate(conts):
            if c[1] == 'run': flags[i // 8] |= 1 << (i % 8)
        out += bytes(flags)
    for c in conts:
        out += u16(c[0]) + u16((c[3] - 1) & 0xFFFF)
    bodies = []
    for c in conts:
        if c[1] == 'array': bodies.append(b''.join(u16(v) for v in c[2]))
        elif c[1] == 'bitmap':
            words = [0] * 1024
            for v in c[2]: words[v // 64] |= 1 << (v % 64)
            bodies.append(b''.join(u64(w) for w in words))
        else: bodies.append(u16(len(c[2])) + b''.join(u16(s) + u16(l) for s, l in c[2]))
    want_off = cookie == 12346 or n >= 4
    if want_off:
        pos = len(out) + 4 * n
        offs = []
        for b in bodies: offs.append(pos); pos += len(b)
        if offsets is not None: offs = offsets
        out += b''.join(u32(o) for o in offs)
    return out + b''.join(bodies)

def arr(key, vals): return (key, 'array', list(vals), len(vals))
def bm(key, vals): return (key, 'bitmap', set(vals), len(set(vals)))
def run(key, runs, card=None):
    if card is None: card = sum(l + 1 for s, l in runs)
    return (key, 'run', runs, card)

def decode32(b, pos=0, verbose=True):
    """Decode a 32-bit bitmap per the spec; returns (containers, endpos). containers: list of dict."""
    cookie = struct.unpack_from('<I', b, pos)[0]
    p = pos + 4
    if cookie & 0xFFFF == 12347:
        n = (cookie >> 16) + 1
        nfl = (n + 7) // 8
        flags = b[p:p + nfl]; p += nfl
        isrun = [bool(flags[i // 8] >> (i % 8) & 1) for i in range(n)]
        ck = 12347
    elif cookie == 12346:
        n = struct.unpack_from('<I', b, p)[0]; p += 4
        isrun = [False] * n; ck = 12346
    else:
        raise ValueError('bad cookie %d' % cookie)
    hdr = []
    for i in range(n):
        k, cm1 = struct.unpack_from('<HH', b, p); p += 4
        hdr.append((k, cm1 + 1))
    has_off = ck == 12346 or n >= 4
    offs = None
    if has_off:
        offs = list(struct.unpack_from('<%dI' % n, b, p)); p += 4 * n
    conts = []
    for i, (k, card) in enumerate(hdr):
        if isrun[i]:
            nr = struct.unpack_from('<H', b, p)[0]; p += 2
            rr = [struct.unpack_from('<HH', b, p + 4 * j) for j in range(nr)]; p += 4 * nr
            conts.append(dict(key=k, kind='run', card=card, nruns=nr, runs=rr, off=offs and offs[i]))
        elif card <= 4096:
            vals = list(struct.unpack_from('<%dH' % card, b, p)); p += 2 * card
            conts.append(dict(key=k, kind='array', card=card, nruns=len(runs_of(vals)), first=vals[:4], off=offs and offs[i]))
        else:
            words = struct.unpack_from('<1024Q', b, p); p += 8192
            vals = [w * 64 + j for w, x in enumerate(words) for j in range(64) if x >> j & 1]
            conts.append(dict(key=k, kind='bitmap', card=card, popcnt=len(vals), nruns=len(runs_of(vals)), off=offs and offs[i]))
    return dict(cookie=ck, n=n, has_off=has_off, conts=conts), p

def decode64(b):
    nb = struct.unpack_from('<Q', b, 0)[0]
    p = 8; buckets = []
    for i in range(nb):
        hk = struct.unpack_from('<I', b, p)[0]; p += 4
        d, p = decode32(b, p)
        buckets.append(dict(high=hk, **d))
    return dict(nbuckets=nb, buckets=buckets, trailing=len(b) - p)

def summary32(d):
    return 'cookie=%d n=%d off=%s [%s]' % (d['cookie'], d['n'], d['has_off'], '; '.join(
        '%d:%s c=%d r=%d' % (c['key'], c['kind'], c['card'], c['nruns']) for c in d['conts']))
