# Canonical encoder per the rules derived from probes; compare to ES output byte for byte.
import sys, base64, json
sys.path.insert(0, '.')
from rb import *
from es import req
import probe_agg as pa

def canon32(values):
    by = {}
    for v in sorted(set(values)): by.setdefault(v >> 16, []).append(v & 0xFFFF)
    conts = []
    for k in sorted(by):
        lows = by[k]; c = len(lows); rr = runs_of(lows); r = len(rr)
        cur = 2 * c if c <= 4096 else 8192
        if 2 + 4 * r < cur: conts.append(run(k, [(a, b - a) for a, b in rr]))
        elif c <= 4096: conts.append(arr(k, lows))
        else: conts.append(bm(k, lows))
    return raw32(conts)

def canon64(values):
    by = {}
    for v in sorted(set(values)): by.setdefault(v >> 32, []).append(v & 0xFFFFFFFF)
    out = u64(len(by))
    for h in sorted(by): out += u32(h) + canon32(by[h])
    return out

def fetch(idx, setname, field):
    st, r = req('POST', '/%s/_search' % idx, {'size': 0, 'query': {'term': {'set': setname}}, 'aggs': {'b': {'roaring_bitmap': {'field': field}}}})
    return r['aggregations']['b']['value']

if __name__ == '__main__':
    ok = bad = 0
    for name, vals in pa.INT_SETS.items():
        got = fetch('zz-rb-agg', 'i_' + name, 'v'); exp = b64(canon32(vals))
        if got == exp: ok += 1
        else: bad += 1; print('MISMATCH int', name)
    for name, vals in pa.LONG_SETS.items():
        got = fetch('zz-rb-agg', 'l_' + name, 'l'); exp = b64(canon64(vals))
        if got == exp: ok += 1
        else: bad += 1; print('MISMATCH long', name, got[:80], exp[:80])
    print('ok', ok, 'bad', bad)
