# Ad-hoc probes that were run inline (recorded here verbatim for reproducibility).
# Outputs: agg2b.json (run|run unions), agg3b.json (3-shard fold order), batched reduce counts,
# agg4.json (empty/unmapped/index_terms/mixed widths), agg-neg.json (negative values).
import sys, json, collections
sys.path.insert(0, '.')
from rb import *
from es import req

def run_or_run():  # on zz-rb-2sh (2 shards), see probe_2sh.py
    import probe_2sh as p
    base = list(range(10)) + list(range(100, 110))
    a = [200 + 2 * i for i in range(14)]; b = [300 + 2 * i for i in range(14)]
    cases = {'rr_union_array_smaller': (base + a, base + b), 'rr_union_tie': (base + a[:8], base + b[:7])}
    rs = p.find_routings()
    for name, (x, y) in cases.items():
        docs = [{'index': {'routing': rs[0]}}, {'set': name, 'v': x}, {'index': {'routing': rs[1]}}, {'set': name, 'v': y}]
        req('POST', '/zz-rb-2sh/_bulk?refresh=true', docs, ndjson=True)
    return [{'case': n, 'shard0': p.describe('v', p.one(n, 'v', 0)), 'shard1': p.describe('v', p.one(n, 'v', 1)),
             'both': p.describe('v', p.one(n, 'v'))} for n in cases]

def routings3():
    rs = {}
    for i in range(200):
        r = 'r%d' % i
        sh = req('GET', '/zz-rb-3sh/_search_shards?routing=%s' % r)[1]['shards'][0][0]['shard']
        rs.setdefault(sh, r)
        if len(rs) == 3: return rs

def fold_order():  # on zz-rb-3sh (3 shards), see probe_3sh.py
    import probe_3sh as p
    R = list(range(100)); S = [200 + 4 * i for i in range(102)]; F = [201, 202, 203]
    cases = {'mid_arr_run_S_F': (R, S, F), 'mid_arr_S_F_run': (S, F, R), 'mid_arr_S_run_F': (S, R, F)}
    rs = routings3()
    for name, parts in cases.items():
        docs = []
        for sh, vals in enumerate(parts): docs += [{'index': {'routing': rs[sh]}}, {'set': name, 'v': vals}]
        req('POST', '/zz-rb-3sh/_bulk?refresh=true', docs, ndjson=True)
    return [dict({'case': n, 'all': p.describe('v', p.one(n))}, **{'shard%d' % s: p.describe('v', p.one(n, s)) for s in range(3)}) for n in cases]

def batched():
    import probe_3sh as p
    rs = routings3(); docs = []
    for sh, vals in enumerate(([0, 1, 2], [3], [10])): docs += [{'index': {'routing': rs[sh]}}, {'set': 'batched', 'v': vals}]
    req('POST', '/zz-rb-3sh/_bulk?refresh=true', docs, ndjson=True)
    res = collections.Counter()
    for bs in (None, 2):
        for i in range(15):
            path = '/zz-rb-3sh/_search' + ('?batched_reduce_size=%d' % bs if bs else '')
            st, r = req('POST', path, {'size': 0, 'query': {'term': {'set': 'batched'}}, 'aggs': {'b': {'roaring_bitmap': {'field': 'v'}}}})
            res[(bs, p.describe('v', r['aggregations']['b']['value']), r.get('num_reduce_phases'))] += 1
    return res

def empty_unmapped_terms():
    mp = {'properties': {'v': {'type': 'integer'}, 'l': {'type': 'long'}, 'k': {'type': 'keyword'}}}
    req('PUT', '/zz-rb-nodocs', {'settings': {'number_of_shards': 1, 'number_of_replicas': 0}, 'mappings': mp})
    req('PUT', '/zz-rb-novals', {'settings': {'number_of_shards': 2, 'number_of_replicas': 0}, 'mappings': mp})
    req('POST', '/zz-rb-novals/_doc?refresh=true', {'k': 'x'})
    req('PUT', '/zz-rb-lv', {'settings': {'number_of_shards': 1, 'number_of_replicas': 0}, 'mappings': {'properties': {'v': {'type': 'long'}}}})
    req('POST', '/zz-rb-lv/_doc?refresh=true', {'v': 7})
    req('PUT', '/zz-rb-it', {'settings': {'number_of_shards': 1, 'number_of_replicas': 0}, 'mappings': {'properties': {'v': {'type': 'integer', 'index_terms': True}}}})
    for v in [0, 1, 2, 10, 11, 12, 20]: req('POST', '/zz-rb-it/_doc?refresh=true', {'v': v})
    # then: roaring_bitmap on v / l / nosuch for zz-rb-nodocs, zz-rb-novals; match_all on zz-rb-it;
    # zz-rb-it,zz-rb-nodocs; zz-rb-it,zz-rb-lv (integer + long); unmapped field on one and two indices.

def negatives():
    req('PUT', '/zz-rb-neg', {'settings': {'number_of_shards': 1, 'number_of_replicas': 0}, 'mappings': {'properties': {
        'v': {'type': 'integer'}, 'l': {'type': 'long'}, 'vt': {'type': 'integer', 'index_terms': True}}}})
    req('POST', '/zz-rb-neg/_bulk?refresh=true', [{'index': {}}, {'v': [3, -5], 'l': -9223372036854775808, 'vt': [-7, 4]}], ndjson=True)
    # then: roaring_bitmap on v, l, vt (match_all)
