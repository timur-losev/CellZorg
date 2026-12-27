# Reduce tie-break: which input combinations turn a tie (2c == 2+4r) into a run container.
import sys, json
sys.path.insert(0, '.')
from rb import *
from es import req
from probe_agg import describe, runs
from canon import canon32

def ev(a, n, step=2): return [a + step * i for i in range(n)]
CASES = {  # name -> per-shard value lists (3 shards)
  'rr_tie': (list(range(10)) + [20, 22, 24], list(range(10)) + [26, 28, 30, 32], []),       # run|run union c17 r8 tie
  'run_bigarr_tie': (list(range(2049)), ev(3000, 2046), []),                                 # run(c2049)|array(c2046) union c4095 r2047 tie
  'run_arr_tie_s97': (list(range(100)), ev(200, 97), []),
  'arr_arr_run_tie': (ev(20, 3), ev(26, 4), list(range(10))),                                 # union c17 r8 tie, run last
  'run_arr_arr_tie': (list(range(10)), ev(20, 3), ev(26, 4)),
  'arr_arr_tie_3': (ev(20, 3), ev(26, 4), list(range(10, 13)) ),                              # all arrays: {20..32 step2} c7 + {10,11,12} -> c10 r8? not tie
  'arr3_tie': ([0, 1, 2], [10, 11, 12], [20]),                                                # arrays only, tie c7 r3
  'run_covered_by_union_tie_pairs': (list(range(4)), [10, 11, 20, 21, 30], []),               # run(0..3)|array -> c9 r4 tie
  'run_then_empty_then_arr_tie': (list(range(10)), [], ev(20, 7)),
}

def setup():
    print(req('PUT', '/zz-rb-3sh', {'settings': {'number_of_shards': 3, 'number_of_replicas': 0},
        'mappings': {'properties': {'set': {'type': 'keyword'}, 'v': {'type': 'integer'}}}}))
    rs = {}
    for i in range(200):
        r = 'r%d' % i
        sh = req('GET', '/zz-rb-3sh/_search_shards?routing=%s' % r)[1]['shards'][0][0]['shard']
        rs.setdefault(sh, r)
        if len(rs) == 3: break
    print(rs)
    for name, parts in CASES.items():
        docs = []
        for sh, vals in enumerate(parts):
            if vals: docs += [{'index': {'routing': rs[sh]}}, {'set': name, 'v': vals}]
        print(name, req('POST', '/zz-rb-3sh/_bulk', docs, ndjson=True)[1]['errors'])
    print(req('POST', '/zz-rb-3sh/_refresh'))

def one(name, pref=None):
    path = '/zz-rb-3sh/_search' + ('?preference=_shards:%d' % pref if pref is not None else '')
    st, r = req('POST', path, {'size': 0, 'query': {'term': {'set': name}}, 'aggs': {'b': {'roaring_bitmap': {'field': 'v'}}}})
    return r['aggregations']['b']['value']

def run():
    out = []
    for name, parts in CASES.items():
        row = {'case': name}
        for sh in range(3): row['shard%d' % sh] = describe('v', one(name, sh))
        both = one(name); row['all'] = describe('v', both); row['all_value'] = both
        allv = sorted(set(sum(parts, [])))
        row['single_shard_canonical'] = describe('v', b64(canon32(allv)))
        out.append(row)
        print(name); [print('   ', k, row[k]) for k in ('shard0', 'shard1', 'shard2', 'all', 'single_shard_canonical')]
    with open('agg3.json', 'wb') as f: f.write(json.dumps(out, indent=1).encode())

if __name__ == '__main__':
    {'setup': setup, 'run': run}[sys.argv[1]]()
