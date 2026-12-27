# Two-shard reduce: does OR + re-optimize change the encoding choice?
import sys, json, base64
sys.path.insert(0, '.')
from rb import *
from es import req
from probe_agg import describe, runs

IDX = 'zz-rb-2sh'
def ev(a, b, step=2): return list(range(a, b, step))
# name -> (values on shard A, values on shard B); field 'v' (integer) unless name starts with l_
CASES = {
  't1_run_then_arr_tie': (list(range(10)), ev(20, 34)),     # union c=17 r=8 -> run 34 == array 34
  't1_arr_then_run_tie': (ev(20, 34), list(range(10))),
  't2_tie_c3_vs_empty': ([0, 1, 2], []),
  't3_tie_c7_split': ([0, 1, 2], [10, 11, 12, 20]),          # union c7 r3 tie, both shards arrays
  't4_runs_to_2048': (runs([(4 * i, 3) for i in range(2047)]), list(range(9000, 9003))),  # run(2047)+array -> 2048 runs c6144
  't4b_runs_to_2048_rr': (runs([(4 * i, 3) for i in range(2047)]), list(range(9000, 9010))),  # run+run -> 2048 runs c6151
  't5_run_arr_bigger': (list(range(100)), ev(200, 402)),     # union c=201 r=102: run 410 > array 402
  't6_same_tie_both': ([0, 1, 2], [0, 1, 2]),
  't7_run_plus_run_merge': (list(range(10)), list(range(10, 20))),  # union single run
  't8_run_or_run_tie_c4095': (runs([(0, 3)] + [(10 + 4 * i, 2) for i in range(1000)]), runs([(10 + 4 * i, 2) for i in range(1000, 2046)])),
  't9_bitmap_or_run_full': (list(range(0, 65536, 2)), list(range(1, 65536, 2))),   # bitmap|bitmap -> full
  't10_arrays_to_bitmap': (ev(0, 8192, 2)[:3000], ev(0, 8192, 2)[3000:]),          # array|array -> c4096 r4096 array
  't11_arrays_to_bitmap4097': (ev(0, 8194, 2)[:3000], ev(0, 8194, 2)[3000:]),
  'l_t1_run_then_arr_tie': ([2**32 + v for v in range(10)], [2**32 + v for v in ev(20, 34)]),
  'l_t2_buckets': ([0, 2**32], [2**33, 2**40]),
}

def chunks(lst, n=20000):
    for i in range(0, len(lst), n): yield lst[i:i + n]

def find_routings():
    rs = {}
    for i in range(50):
        r = 'r%d' % i
        st, b = req('GET', '/%s/_search_shards?routing=%s' % (IDX, r))
        sh = b['shards'][0][0]['shard']
        rs.setdefault(sh, r)
        if len(rs) == 2: break
    return rs

def setup():
    print(req('PUT', '/' + IDX, {'settings': {'number_of_shards': 2, 'number_of_replicas': 0},
        'mappings': {'properties': {'set': {'type': 'keyword'}, 'v': {'type': 'integer'}, 'l': {'type': 'long'}}}}))
    rs = find_routings(); print('routings', rs)
    for name, (a, b) in CASES.items():
        fld = 'l' if name.startswith('l_') else 'v'
        docs = []
        for shard, vals in ((0, a), (1, b)):
            for c in chunks(vals):
                docs += [{'index': {'routing': rs[shard]}}, {'set': name, fld: c}]
        r = req('POST', '/%s/_bulk' % IDX, docs, ndjson=True)[1]
        print(name, r['errors'])
    print(req('POST', '/%s/_refresh' % IDX))

def one(name, fld, pref=None):
    body = {'size': 0, 'track_total_hits': True, 'query': {'term': {'set': name}},
            'aggs': {'b': {'roaring_bitmap': {'field': fld}}}}
    path = '/%s/_search' % IDX + ('?preference=_shards:%d' % pref if pref is not None else '')
    st, r = req('POST', path, body)
    return r['aggregations']['b']['value']

def run():
    out = []
    for name in CASES:
        fld = 'l' if name.startswith('l_') else 'v'
        row = {'case': name, 'field': fld}
        for label, pref in (('both', None), ('shard0', 0), ('shard1', 1)):
            val = one(name, fld, pref)
            row[label] = {'value': val if len(val) < 200 else None, 'decoded': describe(fld, val)}
        out.append(row)
        print(name); [print('   ', k, row[k]['decoded']) for k in ('shard0', 'shard1', 'both')]
    with open('agg2.json', 'wb') as f: f.write(json.dumps(out, indent=1).encode())

if __name__ == '__main__':
    {'setup': setup, 'run': run}[sys.argv[1]]()
