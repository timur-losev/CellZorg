# roaring_bitmap aggregation: canonical encodings, 1-shard and 2-shard.
import sys, json, base64
sys.path.insert(0, '.')
from rb import *
from es import req

def runs(spec):  # spec: list of (start, length)
    s = []
    for a, l in spec: s += range(a, a + l)
    return s

K = 65536
INT_SETS = {
  'single0': [0], 'single65535': [65535], 'single65536': [65536], 'singlemax': [2**31 - 1],
  'sparse': [1, 1000, 70000, 2**20, 2**31 - 1],
  'arr2_r1': [0, 1],                       # run 6 > array 4
  'tie_c3_r1': [0, 1, 2],                  # run 6 == array 6
  'c4_r1': [0, 1, 2, 3],                   # run 6 < array 8
  'tie_c7_r3': [0, 1, 2, 10, 11, 12, 20],  # 14 == 14
  'c8_r3': [0, 1, 2, 10, 11, 12, 20, 21],  # 14 < 16
  'c6_r3': [0, 1, 10, 11, 20, 21],         # 14 > 12
  'arr4096_sparse': list(range(0, 8192, 2)),        # c4096 r4096
  'arr4096_consec': list(range(4096)),              # c4096 r1
  'bm4097_sparse': list(range(0, 8194, 2)),         # c4097 r4097
  'tie_c4095_r2047': runs([(0, 3)] + [(10 + 4 * i, 2) for i in range(2046)]),  # c=3+4092=4095 r=2047: 8190==8190
  'c4096_r2047': runs([(0, 4)] + [(10 + 4 * i, 2) for i in range(2046)]),      # 8190 < 8192
  'c4096_r2048': runs([(10 + 4 * i, 2) for i in range(2048)]),                 # 8194 > 8192
  'bm_r2047': runs([(4 * i, 3) for i in range(2047)]),   # c6141 r2047 8190 < 8192
  'bm_r2048': runs([(4 * i, 3) for i in range(2048)]),   # c6144 r2048 8194 > 8192
  'bm_r1': list(range(5000)),
  'full': list(range(K)),
  'full_minus1': list(range(1, K)),
  'full_minus_mid': [v for v in range(K) if v != 30000],
  'three_run_containers': runs([(0, 10), (K, 10), (2 * K, 10)]),
  'four_run_containers': runs([(0, 10), (K, 10), (2 * K, 10), (3 * K, 10)]),
  'four_array_containers': [0, K, 2 * K, 3 * K],
  'mixed_run_array': runs([(0, 10)]) + [K + 1, K + 5] + runs([(2 * K, 100)]) + [3 * K + 7, 4 * K, 4 * K + 9] ,
  'span_keys_run': list(range(K - 50, K + 50)),
  'high_key_7fff': runs([(2**31 - 100, 100)]),
}
L32 = 2**32
LONG_SETS = {
  'single0': [0], 'single2^32': [L32], 'singlemax': [2**63 - 1],
  'buckets': [0, 1, L32, L32 + 1, 2**40, 2**63 - 1],
  'cross_bucket_run': list(range(L32 - 10, L32 + 10)),
  'tie_c3_r1': [0, 1, 2], 'c4_r1': [0, 1, 2, 3],
  'bucket_many_containers': runs([(L32 + 0, 10), (L32 + K, 10), (L32 + 2 * K, 10), (L32 + 3 * K, 10)]),
  'bm_r2047': [L32 * 3 + v for v in runs([(4 * i, 3) for i in range(2047)])],
  'bm_r2048': [L32 * 3 + v for v in runs([(4 * i, 3) for i in range(2048)])],
}

def chunks(lst, n=20000):
    for i in range(0, len(lst), n): yield lst[i:i + n]

def setup1():
    for idx in ('zz-rb-agg',):
        print(req('PUT', '/' + idx, {'settings': {'number_of_shards': 1, 'number_of_replicas': 0},
            'mappings': {'properties': {'set': {'type': 'keyword'}, 'v': {'type': 'integer'}, 'l': {'type': 'long'}}}}))
        for name, vals in INT_SETS.items():
            docs = []
            for c in chunks(vals): docs += [{'index': {}}, {'set': 'i_' + name, 'v': c}]
            print(name, req('POST', '/%s/_bulk' % idx, docs, ndjson=True)[1]['errors'])
        for name, vals in LONG_SETS.items():
            docs = []
            for c in chunks(vals): docs += [{'index': {}}, {'set': 'l_' + name, 'l': c}]
            print(name, req('POST', '/%s/_bulk' % idx, docs, ndjson=True)[1]['errors'])
        print(req('POST', '/%s/_refresh' % idx))

def agg(idx, setname, field, extra=None):
    body = {'size': 0, 'track_total_hits': True, 'query': {'term': {'set': setname}},
            'aggs': {'b': {'roaring_bitmap': {'field': field}}}}
    st, r = req('POST', '/%s/_search' % idx, body)
    return st, r

def describe(field, val):
    b = base64.b64decode(val)
    if field in ('v',):
        d, end = decode32(b); return summary32(d) + ('' if end == len(b) else ' TRAILING')
    d = decode64(b)
    return 'buckets=%d [%s] trailing=%d' % (d['nbuckets'], ' | '.join('%d: %s' % (x['high'], summary32(x)) for x in d['buckets']), d['trailing'])

def run1():
    out = []
    for name, vals in INT_SETS.items():
        st, r = agg('zz-rb-agg', 'i_' + name, 'v')
        val = r['aggregations']['b']['value']
        out.append({'set': 'i_' + name, 'field': 'v', 'n': len(vals), 'status': st, 'value': val if len(val) < 300 else None,
                    'value_len': len(val), 'decoded': describe('v', val)})
        # check decoded content matches
        print(name, '|', describe('v', val))
    for name, vals in LONG_SETS.items():
        st, r = agg('zz-rb-agg', 'l_' + name, 'l')
        val = r['aggregations']['b']['value']
        out.append({'set': 'l_' + name, 'field': 'l', 'n': len(vals), 'status': st, 'value': val if len(val) < 300 else None,
                    'value_len': len(val), 'decoded': describe('l', val)})
        print(name, '|', describe('l', val))
    # nothing matches; unmapped field
    for fld in ('v', 'l', 'nosuchfield'):
        st, r = agg('zz-rb-agg', 'nomatch', fld)
        out.append({'set': 'nomatch', 'field': fld, 'status': st, 'response_aggs': r.get('aggregations', r)})
        print('nomatch', fld, st, r.get('aggregations', r))
    with open('agg1.json', 'wb') as f: f.write(json.dumps(out, indent=1).encode())

if __name__ == '__main__':
    {'setup1': setup1, 'run1': run1}[sys.argv[1]]()
