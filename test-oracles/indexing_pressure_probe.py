# SPDX-License-Identifier: AGPL-3.0-only
# Method: original (test oracle)
#
# Indexing pressure oracle: runs the same writes against a reference node and
# a target node and compares, write by write, how much each adds to the
# node's indexing pressure totals (GET /_nodes/_local/stats/indexing_pressure,
# memory.total). The totals themselves differ between nodes; the deltas of a
# write are a function of the request only (the JVM's request object sizes,
# ids and source bytes), so they must be equal.
#
#   python -I test-oracles/indexing_pressure_probe.py http://127.0.0.1:9250 http://127.0.0.1:9203
#
# (an address, not localhost: on Windows each localhost connection first
# tries ::1 and waits a second)
#
# It creates and deletes the index zz-ip (and zz-ip-auto, which a bulk
# auto-creates). No other write may run on either node meanwhile.

import json
import sys
import urllib.error
import urllib.request

ND = 'application/x-ndjson'
JS = 'application/json'

SCENARIOS = {
    'one shard': (1, 0, [
        ('PUT', '/zz-ip/_doc/1', '{"a":1}', JS),
        ('PUT', '/zz-ip/_doc/12345', '{"a":1,"b":"xxxxxxxxxx"}', JS),
        ('POST', '/zz-ip/_doc', '{"a":1}', JS),
        ('DELETE', '/zz-ip/_doc/1', None, None),
        # the update charges the index request it becomes (the merged source)
        ('POST', '/zz-ip/_update/12345', '{"doc":{"c":2}}', JS),
        ('POST', '/_bulk', '{"index":{"_index":"zz-ip","_id":"7"}}\n{"a":1}\n{"index":{"_index":"zz-ip"}}\n{"a":22}\n'
                           '{"delete":{"_index":"zz-ip","_id":"7"}}\n', ND),
        ('POST', '/zz-ip/_bulk', '{"create":{"_id":"8"}}\n{"a":1}\n', ND),
        ('PUT', '/zz-ip/_doc/%C3%A9t%C3%A9%F0%9F%98%80', '{"a":"\\u00e9"}', JS),
        ('POST', '/_bulk?refresh=true', '{"index":{"_index":"zz-ip","_id":"r"}}\n{"a":1}\n', ND),
        # sources that fail to parse are charged before they fail
        ('POST', '/_bulk', '{"index":{"_index":"zz-ip","_id":"x"}}\n{"a":\n', ND),
        ('POST', '/zz-ip/_doc/bad', '{"a":', JS),
        # a bulk body that fails to parse charges nothing
        ('POST', '/_bulk', '{"index":{"_index":"zz-ip"\n{"a":1}\n', ND),
    ]),
    'two shards': (2, 0, [
        ('PUT', '/zz-ip/_doc/1', '{"a":1}', JS),
        # a noop update and an update of a missing document write nothing
        ('POST', '/zz-ip/_update/1', '{"doc":{"a":1}}', JS),
        ('POST', '/zz-ip/_update/nope', '{"doc":{"a":1}}', JS),
        ('POST', '/zz-ip/_update/u1', '{"doc":{"a":1},"doc_as_upsert":true}', JS),
        ('POST', '/zz-ip/_update/u2', '{"doc":{"a":1},"upsert":{"b":2}}', JS),
        ('PUT', '/zz-ip/_doc/1?if_seq_no=99&if_primary_term=1', '{"a":1}', JS),
        ('PUT', '/zz-ip/_create/1', '{"a":1}', JS),
        ('POST', '/_bulk', '{"update":{"_index":"zz-ip","_id":"1"}}\n{"doc":{"z":3}}\n', ND),
        ('POST', '/_bulk', '{"update":{"_index":"zz-ip","_id":"n2"}}\n{"doc":{"z":3},"upsert":{"q":1}}\n', ND),
        ('POST', '/_bulk', ''.join('{"index":{"_index":"zz-ip","_id":"%s"}}\n{"a":1}\n' % i for i in 'abcd'), ND),
        ('POST', '/_bulk', '{"index":{"_index":"zz-ip-auto","_id":"a"}}\n{"a":1}\n', ND),
        ('PUT', '/zz-ip/_doc/sp', '{ "a" : 1 ,\n "b": [1, 2] }', JS),
    ]),
    # the replica is never assigned on one node: short of active copies,
    # the primary stage is charged twice (the attempt, and its retry when
    # the timeout ends)
    'one replica': (1, 1, [
        ('PUT', '/zz-ip/_doc/w?wait_for_active_shards=2&timeout=0s', '{"a":1}', JS),
        ('PUT', '/zz-ip/_doc/w?wait_for_active_shards=2&timeout=1s', '{"a":1}', JS),
        ('PUT', '/zz-ip/_doc/w', '{"a":1}', JS),
    ]),
}


def request(base, method, path, body=None, content_type=None):
    data = body.encode() if body is not None else None
    r = urllib.request.Request(base + path, data=data, method=method)
    if content_type:
        r.add_header('Content-Type', content_type)
    try:
        with urllib.request.urlopen(r, timeout=60) as resp:
            return resp.status, resp.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()


def totals(base):
    s = json.loads(request(base, 'GET', '/_nodes/_local/stats/indexing_pressure')[1])
    return next(iter(s['nodes'].values()))['indexing_pressure']['memory']['total']


def run(base, shards, replicas, ops):
    request(base, 'DELETE', '/zz-ip')
    request(base, 'DELETE', '/zz-ip-auto')
    body = '{"settings":{"number_of_shards":%d,"number_of_replicas":%d}}' % (shards, replicas)
    request(base, 'PUT', '/zz-ip', body, JS)
    out = []
    try:
        for method, path, body, content_type in ops:
            before = totals(base)
            status, _ = request(base, method, path, body, content_type)
            after = totals(base)
            out.append((method, path, status, {k: after[k] - before[k] for k in after if after[k] != before[k]}))
    finally:
        request(base, 'DELETE', '/zz-ip')
        request(base, 'DELETE', '/zz-ip-auto')
    return out


def main():
    reference, target = sys.argv[1], sys.argv[2]
    same = total = 0
    for name, (shards, replicas, ops) in SCENARIOS.items():
        for es, cz in zip(run(reference, shards, replicas, ops), run(target, shards, replicas, ops)):
            total += 1
            if es == cz:
                same += 1
                print('MATCH', name, es[0], es[1], es[2], es[3])
            else:
                print('DIFF ', name, es[0], es[1])
                print('   es:', es[2], es[3])
                print('   cz:', cz[2], cz[3])
    print(f'indexing pressure: {same}/{total} writes charge the same')
    return 0 if same == total else 1


if __name__ == '__main__':
    sys.exit(main())
