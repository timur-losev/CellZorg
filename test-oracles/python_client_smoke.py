# SPDX-License-Identifier: AGPL-3.0-only
# Method: original (test oracle)
#
# L6 smoke test of the official Python client (elasticsearch-py 9.x,
# Apache-2.0, installed in a scratch virtual environment, never vendored):
# the calls an application makes first (info, index lifecycle, bulk and
# scan helpers, search with aggregations, point in time with search_after,
# update and delete, by-query, aliases, mappings and settings, reindex,
# msearch and mget, cluster and cat APIs, templates and pipelines, error
# classes), each checked against its expected result. Run it against a
# reference node and a target node:
#   python -m venv venv && venv/bin/pip install "elasticsearch>=9,<10"
#   venv/bin/python test-oracles/python_client_smoke.py http://127.0.0.1:9200
import sys
import traceback

from elasticsearch import Elasticsearch, helpers

url = sys.argv[1] if len(sys.argv) > 1 else "http://127.0.0.1:9203"
es = Elasticsearch(url, request_timeout=30)
idx = "zz-client-smoke"
results = []


def check(name, fn):
    try:
        fn()
        results.append((name, "ok", ""))
    except Exception as e:  # noqa: BLE001
        results.append((name, "FAIL", f"{type(e).__name__}: {e}"[:300]))
        traceback.print_exc(limit=2)


def info():
    r = es.info()
    assert r["version"]["number"].startswith("9."), r


def ping():
    assert es.ping()


def create():
    es.options(ignore_status=404).indices.delete(index=idx)
    es.indices.create(index=idx, mappings={"properties": {"title": {"type": "text"}, "n": {"type": "integer"}, "tag": {"type": "keyword"}, "ts": {"type": "date"}}}, settings={"number_of_shards": 1})
    assert es.indices.exists(index=idx)


def index_get():
    r = es.index(index=idx, id="1", document={"title": "hello world", "n": 1, "tag": "a", "ts": "2024-01-01"}, refresh=True)
    assert r["result"] == "created", r
    d = es.get(index=idx, id="1")
    assert d["_source"]["n"] == 1


def bulk():
    actions = ({"_index": idx, "_id": str(i), "_source": {"title": f"doc {i}", "n": i, "tag": "b" if i % 2 else "c", "ts": f"2024-01-{i % 28 + 1:02d}"}} for i in range(2, 502))
    ok, errors = helpers.bulk(es, actions, refresh=True)
    assert ok == 500 and not errors, (ok, errors)


def search():
    r = es.search(index=idx, query={"match": {"title": "doc"}}, size=5, aggs={"tags": {"terms": {"field": "tag"}}, "avg_n": {"avg": {"field": "n"}}, "by_month": {"date_histogram": {"field": "ts", "calendar_interval": "month"}}})
    assert r["hits"]["total"]["value"] == 500, r["hits"]["total"]
    assert len(r["aggregations"]["tags"]["buckets"]) == 2


def count():
    assert es.count(index=idx)["count"] == 501


def scan():
    n = sum(1 for _ in helpers.scan(es, index=idx, query={"query": {"match_all": {}}}, size=100))
    assert n == 501, n


def pit_search_after():
    pit = es.open_point_in_time(index=idx, keep_alive="1m")["id"]
    seen, after = 0, None
    while True:
        body = {"size": 200, "sort": [{"n": "asc"}], "pit": {"id": pit, "keep_alive": "1m"}}
        if after:
            body["search_after"] = after
        r = es.search(**body)
        hits = r["hits"]["hits"]
        if not hits:
            break
        seen += len(hits)
        after = hits[-1]["sort"]
        pit = r["pit_id"]
    es.close_point_in_time(id=pit)
    assert seen == 501, seen


def update_delete():
    es.update(index=idx, id="1", doc={"n": 42}, refresh=True)
    assert es.get(index=idx, id="1")["_source"]["n"] == 42
    es.update(index=idx, id="1", script={"source": "ctx._source.n += params.d", "params": {"d": 1}}, refresh=True)
    assert es.get(index=idx, id="1")["_source"]["n"] == 43
    es.delete(index=idx, id="1", refresh=True)
    assert not es.exists(index=idx, id="1")


def by_query():
    r = es.update_by_query(index=idx, query={"term": {"tag": "b"}}, script={"source": "ctx._source.n = 0"}, refresh=True)
    assert r["updated"] == 250, r
    r = es.delete_by_query(index=idx, query={"term": {"tag": "c"}}, refresh=True)
    assert r["deleted"] == 250, r


def aliases_mapping_settings():
    es.indices.put_alias(index=idx, name=idx + "-alias")
    assert idx in es.indices.get_alias(name=idx + "-alias")
    es.indices.put_mapping(index=idx, properties={"extra": {"type": "keyword"}})
    assert "extra" in es.indices.get_mapping(index=idx)[idx]["mappings"]["properties"]
    es.indices.put_settings(index=idx, settings={"index": {"number_of_replicas": 0}})
    assert es.indices.get_settings(index=idx)[idx]["settings"]["index"]["number_of_replicas"] == "0"


def reindex():
    es.options(ignore_status=404).indices.delete(index=idx + "-copy")
    r = es.reindex(source={"index": idx}, dest={"index": idx + "-copy"}, refresh=True)
    assert r["created"] == 250, r
    es.indices.delete(index=idx + "-copy")


def msearch_mget():
    r = es.msearch(searches=[{"index": idx}, {"query": {"match_all": {}}, "size": 1}, {"index": idx}, {"query": {"term": {"tag": "b"}}, "size": 0}])
    assert len(r["responses"]) == 2
    r = es.mget(index=idx, ids=["3", "5", "nope"])
    assert [d["found"] for d in r["docs"]] == [True, True, False]


def cluster_cat():
    assert es.cluster.health()["status"] in ("green", "yellow")
    es.cat.indices(format="json")
    es.nodes.info()
    es.nodes.stats()
    es.cluster.state(metric="metadata")


def templates_pipelines():
    es.indices.put_index_template(name="zz-client-tpl", index_patterns=["zz-client-tpl-*"], template={"settings": {"number_of_shards": 1}})
    es.ingest.put_pipeline(id="zz-client-pipe", processors=[{"set": {"field": "p", "value": "x"}}])
    es.index(index="zz-client-tpl-1", id="1", document={"a": 1}, pipeline="zz-client-pipe", refresh=True)
    assert es.get(index="zz-client-tpl-1", id="1")["_source"]["p"] == "x"
    es.indices.delete(index="zz-client-tpl-1")
    es.ingest.delete_pipeline(id="zz-client-pipe")
    es.indices.delete_index_template(name="zz-client-tpl")


def errors():
    from elasticsearch import NotFoundError, BadRequestError
    try:
        es.get(index=idx, id="missing-doc")
        raise AssertionError("no 404")
    except NotFoundError:
        pass
    try:
        es.search(index=idx, query={"bogus": {}})
        raise AssertionError("no 400")
    except BadRequestError as e:
        assert e.meta.status == 400


def cleanup():
    es.indices.delete(index=idx)


for name, fn in [(n, f) for n, f in globals().items() if callable(f) and f.__module__ == "__main__" and n not in ("check",)]:
    if name in ("Elasticsearch",):
        continue
    check(name, fn)

for r in results:
    print("\t".join(r))
print(f"{sum(1 for r in results if r[1] == 'ok')}/{len(results)} passed")
