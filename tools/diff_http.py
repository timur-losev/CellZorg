# SPDX-License-Identifier: AGPL-3.0-only
# Method: original.
"""HTTP differential (TESTING.md L2): send each request to real ES (:9200) and
cz-node (:9201), normalize the values that legitimately differ between two
nodes, compare status, the Location, Allow and Content-Type headers and body
bytes exactly.

Usage: python -I diff_http.py <cases.json> [<cases.json> ...]

A case is an object:
  method, path           the request
  body                   JSON value, sent as application/json (or null)
  raw                    a string body sent as-is (application/x-ndjson for
                         paths containing _bulk, else application/json)
  headers                extra request headers: an object (a null value
                         leaves that header out, e.g. a body without
                         Content-Type) or a list of [name, value] pairs
                         (sent in order, repeats included)
  compare                false for setup / teardown steps (default true)
  repeat                 how many times to send a setup step to each node
                         (default 1): warm-up traffic, where ES's output
                         depends on how far its JIT has compiled the code
                         (DIVERGENCES D-0026)
  unordered_keys         true when ES itself does not fix the order of the
                         top-level keys (maps whose iteration order depends
                         on per-JVM identity hashes): the top-level members
                         are compared as a set, each value still byte for
                         byte
  unordered_member       the name of a top-level member holding an object
                         whose own members ES orders by a salted hash (a
                         HashMap over index UUIDs): those members are
                         compared as a set, each value byte for byte
  unordered_suppressed   true when ES collects several failures in an order
                         salted per JVM start (DIVERGENCES D-0014): the error
                         and its suppressed exceptions are compared as a
                         multiset, each exception still member for member
                         (root_cause, which follows the first, is left out)
  root_cause_only        true for a search whose every shard fails: ES
                         answers search_phase_execution_exception ("all
                         shards failed"), this node the shards' failure
                         itself (DIVERGENCES D-0001); the status and the
                         root_cause member are compared, byte for byte
  strip_positions        true for an error ES reports with the parser's
                         positions, which this node does not (DIVERGENCES
                         D-0001): a reason's [line:col] prefix, the line and
                         col members, and the positions an empty query clause
                         and a value that is not text are reported at are
                         left out on both sides
  shard_reason           root_cause_only, and further, when this node's error
                         names its causes, its error (without root_cause)
                         against the reason of ES's first failed shard, the
                         CRLF line separators of ES on Windows read as LF
                         (DIVERGENCES D-0048): the causes of a query_string
                         parse failure
  save_scroll_id         a name under which each node's `_scroll_id` of
                         this response is kept: `${name}` in a later case's
                         path, body or raw body reads the same node's id
  save_pit_id            a name under which each node's point in time id
                         of this response (its `id`, else its `pit_id`) is
                         kept, read back as `${name}` like a scroll id
  delay                  seconds to wait before sending the case to either
                         node: for effects ES applies asynchronously after
                         acknowledging the previous request (the refresh
                         after a refresh_interval change)
  mask                   regexes: each match, on either side, is compared
                         as "<masked>" (text ES prints differently from one
                         JVM or moment to the next, DIVERGENCES)
  strip                  regexes: each match is removed from ES's response
                         before comparing (output only the default
                         distribution's x-pack code adds, DIVERGENCES)

A connection closed without any response (ES does this when encoding the
first chunk of a response fails) is recorded as status 0.

Normalized before comparing:
  "took":N                      -> 0
  "index_uuid":"<22 chars>"     -> <uuid>   ("_na_" kept)
  "uuid" / "cluster_uuid" / "index.uuid":"<22 chars>" -> <uuid>
  "creation_date" / "index.creation_date":"<millis>"  -> <date>
  "creation_date_string" / "index.creation_date_string":"..." -> <date>
  "created_date_millis" / "modified_date_millis":<millis> -> <millis>
  "created_date" / "modified_date":"..."               -> <date>  (templates)
  "build_hash" / "build_date" / "build_type":"..." -> <build>  (GET /: each
                                build describes itself)
  [name/<22 chars>]             -> [name/<uuid>]
  "_id":"<20 chars>"            -> <auto>   (only ids the server generated:
                                             test ids must not be 20 long)
  Location /x/_doc/<20 chars>   -> <auto>
  "_scroll_id":"..."            -> <scroll>  (each node's own contexts)
  "pit_id":"..." and an opened point in time's "id":"..." -> <pit ...>: the
                                id decoded to its transport version and its
                                shards (index[shard], context or not; sorted:
                                ES writes them from a HashMap); the
                                node, session and context ids are left out
  [[<22 chars>][N] searcherId   -> [[<session>][<id>] searcherId  (a scroll
                                context's id: the node's session and counter)
Each rule also matches the `"name" : value` layout of ?pretty output.

A file whose name starts with known-divergent- is expected to differ; it
fails when it starts matching (time to drop the DIVERGENCES row).
Exit status: 0 when every compared case matched (or every known-divergent
case differed), 1 otherwise.
"""
import http.client
import json
import os
import re
import sys
import time

UUID = r"[A-Za-z0-9_-]{22}"
AUTO_ID = r"[A-Za-z0-9_-]{20}"


def substitute(text, saved):
    for name, value in saved.items():
        text = text.replace("${" + name + "}", value)
    return text


def call(port, case, saved=None):
    saved = saved or {}
    if saved:
        case = dict(case)
        case["path"] = substitute(case["path"], saved)
        if case.get("raw") is not None:
            case["raw"] = substitute(case["raw"], saved)
        if case.get("body") is not None:
            case["body"] = json.loads(substitute(json.dumps(case["body"]), saved))
    given = case.get("headers", {})
    pairs = list(given.items()) if isinstance(given, dict) else [tuple(h) for h in given]
    names = {k.lower() for k, _ in pairs}
    data = None
    if case.get("raw") is not None:
        data = case["raw"].encode()
        if "content-type" not in names:
            pairs.append(("Content-Type", "application/x-ndjson" if "_bulk" in case["path"] else "application/json"))
    elif case.get("body") is not None:
        data = json.dumps(case["body"], separators=(",", ":")).encode()
        if "content-type" not in names:
            pairs.append(("Content-Type", "application/json"))
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=60)
    try:
        conn.putrequest(case["method"], case["path"], skip_accept_encoding=True)
        for k, v in pairs:
            if v is not None:
                conn.putheader(k, v)
        if data is not None or case["method"] in ("POST", "PUT", "PATCH"):
            conn.putheader("Content-Length", str(len(data or b"")))
        conn.endheaders(data)
        r = conn.getresponse()
        return r.status, r.getheader("Location"), r.read().decode(errors="replace"), r.getheader("Allow"), r.getheader("Content-Type")
    except (http.client.RemoteDisconnected, ConnectionResetError):
        return 0, None, "<connection closed without a response>", None, None
    finally:
        conn.close()


SEP = r"(\s*:\s*)"


class _In:
    def __init__(self, b):
        self.b, self.i = b, 0

    def byte(self):
        self.i += 1
        return self.b[self.i - 1]

    def vint(self):
        v = shift = 0
        while True:
            x = self.byte()
            v |= (x & 0x7F) << shift
            if x < 0x80:
                return v
            shift += 7

    def string(self):
        n = self.vint()
        s = self.b[self.i:self.i + n].decode("utf-8", "replace")
        self.i += n
        return s

    def opt_string(self):
        return self.string() if self.byte() else None


def pit_shape(text):
    """A point in time id as `<pit vN a[0]+,b[1]->`: its version, then each
    shard (+ with a context, - without)."""
    import base64
    try:
        raw = base64.urlsafe_b64decode(text + "=" * (-len(text) % 4))
        r = _In(raw)
        version = r.vint()
        shards = []
        for _ in range(r.vint()):
            index, _uuid, shard = r.string(), r.string(), r.vint()
            r.opt_string()
            alias = r.opt_string()
            ctx = r.byte()
            if ctx:
                r.i += 8
                r.string()
                r.opt_string()
            shards.append("%s%s[%d]%s" % (alias + ":" if alias else "", index, shard, "+" if ctx else "-"))
        # a HashMap over ShardIds, whose order the index UUIDs salt
        return "<pit v%d %s>" % (version, ",".join(sorted(shards)))
    except Exception:  # not an id this tool reads: kept as is
        return text


def norm(body):
    body = re.sub(r'"(pit_id)"' + SEP + r'"([A-Za-z0-9_=-]*)"', lambda m: '"%s"%s"%s"' % (m.group(1), m.group(2), pit_shape(m.group(3))), body)
    body = re.sub(r'^\{"id"' + SEP + r'"([A-Za-z0-9_=-]{40,})"', lambda m: '{"id"%s"%s"' % (m.group(1), pit_shape(m.group(2))), body)
    body = re.sub(r'"took"' + SEP + r'\d+', r'"took"\g<1>0', body)
    body = re.sub(r'"(index_uuid|uuid|cluster_uuid|index\.uuid)"' + SEP + '"' + UUID + '"', r'"\1"\2"<uuid>"', body)
    body = re.sub(r'"((?:index\.)?creation_date)"' + SEP + r'"\d+"', r'"\1"\2"<date>"', body)
    body = re.sub(r'"((?:index\.)?creation_date_string)"' + SEP + r'"[^"]*"', r'"\1"\2"<date>"', body)
    body = re.sub(r'"((?:created|modified)_date_millis)"' + SEP + r'\d+', r'"\1"\2"<millis>"', body)
    body = re.sub(r'"((?:created|modified)_date)"' + SEP + r'"[^"]*"', r'"\1"\2"<date>"', body)
    body = re.sub(r'"(build_hash|build_date|build_type)"' + SEP + r'"[^"]*"', r'"\1"\2"<build>"', body)
    body = re.sub(r"\[([^/\[\]\s\"]+)/" + UUID + r"\]", r"[\1/<uuid>]", body)
    body = re.sub(r'"_id"' + SEP + '"' + AUTO_ID + '"', r'"_id"\g<1>"<auto>"', body)
    body = re.sub(r'"_scroll_id"' + SEP + r'"[A-Za-z0-9_=-]*"', r'"_scroll_id"\g<1>"<scroll>"', body)
    body = re.sub(r"\[\[" + UUID + r"\]\[\d+\] searcherId", "[[<session>][<id>] searcherId", body)
    return body


def top_members(body):
    """(key, exact value text) of each top-level member of a JSON object, or
    None when the body is not one."""
    try:
        pairs = json.loads(body, object_pairs_hook=lambda p: p)
    except ValueError:
        return None
    if not isinstance(pairs, list):
        return None
    decoder = json.JSONDecoder()
    members = []
    # re-locate each top-level value's original text, so values are still
    # compared byte for byte
    pos = body.index("{") + 1
    for _ in pairs:
        key, end = decoder.raw_decode(body, re.compile(r"[\s,]*").match(body, pos).end())
        colon = re.compile(r"\s*:\s*").match(body, end).end()
        _, vend = decoder.raw_decode(body, colon)
        members.append((key, body[colon:vend]))
        pos = vend
    return members


def sort_top_level(body):
    """The top-level members of a JSON object in key order, each value kept
    as the exact text the server wrote."""
    members = top_members(body)
    if members is None:
        return body
    return "{" + ",".join(json.dumps(k) + ":" + v for k, v in sorted(members)) + "}"


def sort_member(body, name):
    """The body with the members of its `name` object in key order: a
    top-level member, a dotted path of members, or a list of those."""
    if isinstance(name, list):
        for n in name:
            body = sort_member(body, n)
        return body
    members = top_members(body)
    if members is None:
        return body
    head, _, rest = name.partition(".")

    def inner(v):
        return sort_member(v, rest) if rest else sort_top_level(v)

    return "{" + ",".join(json.dumps(k) + ":" + (inner(v) if k == head else v) for k, v in members) + "}"


def sort_elements(body, name):
    """The body with the elements of its top-level `name` array sorted, each
    element kept as the exact text the server wrote."""
    members = top_members(body)
    if members is None:
        return body
    decoder = json.JSONDecoder()

    def sorted_array(text):
        elements, pos = [], 1
        while True:
            pos = re.compile(r"[\s,]*").match(text, pos).end()
            if text[pos] == "]":
                break
            _, end = decoder.raw_decode(text, pos)
            elements.append(text[pos:end])
            pos = end
        return "[" + ",".join(sorted(elements)) + "]"

    return "{" + ",".join(json.dumps(k) + ":" + (sorted_array(v) if k == name and v.startswith("[") else v)
                          for k, v in members) + "}"


def error_multiset(body):
    """An error body as the sorted list of its exceptions: the top-level
    error without its suppressed list, then each suppressed exception, each
    re-encoded compactly in its own member order."""
    try:
        doc = json.loads(body, object_pairs_hook=lambda p: p)
    except ValueError:
        return body
    error = dict(doc).get("error") if isinstance(doc, list) else None
    if not isinstance(error, list):
        return body
    suppressed = dict(error).get("suppressed", [])
    main = [(k, v) for k, v in error if k not in ("root_cause", "suppressed")]

    def encode(pairs):
        if isinstance(pairs, list) and all(isinstance(p, tuple) for p in pairs):
            return "{" + ",".join(json.dumps(k) + ":" + encode(v) for k, v in pairs) + "}"
        if isinstance(pairs, list):
            return "[" + ",".join(encode(v) for v in pairs) + "]"
        return json.dumps(pairs, ensure_ascii=False)

    exceptions = sorted([encode(main)] + [encode(s) for s in suppressed])
    rest = [(k, v) for k, v in doc if k != "error"]
    return encode(rest) + " " + " ".join(exceptions)


def norm_location(loc):
    if loc is None:
        return None
    return re.sub(r"/_doc/" + AUTO_ID + r"(\?|$)", r"/_doc/<auto>\1", loc)


def label(c):
    body = c.get("raw") if c.get("raw") is not None else json.dumps(c.get("body"))
    return f"{c['method']} {c['path']} {body.replace(chr(10), '|')[:90]}"


def root_causes(body):
    """The root_cause member of an error response, re-serialized (the body
    unchanged when it is no error)."""
    try:
        error = json.loads(body)["error"]
        return json.dumps(error["root_cause"], separators=(",", ":"))
    except (ValueError, KeyError, TypeError):
        return body


def shard_reasons(es_body, cz_body):
    """A failed search as its root causes and, when this node reports the
    causes of its failure, ES's first failed shard's reason against this
    node's error (DIVERGENCES D-0001: this node answers a query that fails
    on every shard with the shard's failure alone); the line separators of
    Lucene's parse messages as on Linux (D-0048)."""
    def load(body):
        try:
            doc = json.loads(body)
        except ValueError:
            return None
        err = doc.get("error") if isinstance(doc, dict) else None
        return err if isinstance(err, dict) else None

    es, cz = load(es_body), load(cz_body)
    if es is None or cz is None:
        return es_body, cz_body

    def enc(v):
        return json.dumps(v, separators=(",", ":"), ensure_ascii=False).replace("\\r\\n", "\\n")

    es_out, cz_out = enc(es.get("root_cause")), enc(cz.get("root_cause"))
    if "caused_by" in cz:
        es_reason = es["failed_shards"][0]["reason"] if es.get("type") == "search_phase_execution_exception" and es.get("failed_shards") else es
        es_out += " " + enc({k: v for k, v in es_reason.items() if k != "root_cause"})
        cz_out += " " + enc({k: v for k, v in cz.items() if k != "root_cause"})
    return es_out, cz_out


def strip_positions(body):
    """The body without the parser positions Elasticsearch reports and this
    node does not (DIVERGENCES D-0001): a reason's "[line:col] " prefix and
    a parsing_exception's line and col members."""
    body = re.sub(r'"reason":"\[\d+:\d+\] ', '"reason":"', body)
    body = re.sub(r'(empty clause found) at \[\d+:\d+\]', r'\1', body)
    body = re.sub(r'(Expected text) at \d+:\d+ (but found)', r'\1 \2', body)
    return re.sub(r',"line":\d+,"col":\d+', "", body)


def run(path):
    expect_diff = os.path.basename(path).startswith("known-divergent-")
    cases = json.load(open(path, encoding="utf-8"))
    ok = compared = 0
    saved = {9200: {}, 9201: {}}
    for c in cases:
        if c.get("delay"):
            time.sleep(c["delay"])
        es = call(9200, c, saved[9200])
        cz = call(9201, c, saved[9201])
        if c.get("save_scroll_id"):
            for port, r in ((9200, es), (9201, cz)):
                try:
                    saved[port][c["save_scroll_id"]] = json.loads(r[2]).get("_scroll_id", "")
                except ValueError:
                    saved[port][c["save_scroll_id"]] = ""

        if c.get("save_pit_id"):
            for port, r in ((9200, es), (9201, cz)):
                try:
                    d = json.loads(r[2])
                    saved[port][c["save_pit_id"]] = d.get("id") or d.get("pit_id") or ""
                except (ValueError, AttributeError):
                    saved[port][c["save_pit_id"]] = ""
        if not c.get("compare", True):
            for _ in range(c.get("repeat", 1) - 1):
                call(9200, c)
                call(9201, c)
            continue
        compared += 1
        es_body, cz_body = norm(es[2]), norm(cz[2])
        if c.get("unordered_keys"):
            es_body, cz_body = sort_top_level(es_body), sort_top_level(cz_body)
        if c.get("unordered_member"):
            es_body, cz_body = sort_member(es_body, c["unordered_member"]), sort_member(cz_body, c["unordered_member"])
        if c.get("unordered_suppressed"):
            es_body, cz_body = error_multiset(es_body), error_multiset(cz_body)
        if c.get("unordered_elements"):
            es_body, cz_body = sort_elements(es_body, c["unordered_elements"]), sort_elements(cz_body, c["unordered_elements"])
        if c.get("strip_positions"):
            es_body, cz_body = strip_positions(es_body), strip_positions(cz_body)
        if c.get("shard_reason"):
            es_body, cz_body = shard_reasons(es_body, cz_body)
        elif c.get("root_cause_only"):
            es_body, cz_body = root_causes(es_body), root_causes(cz_body)
        # text Elasticsearch prints differently from one JVM to the next
        # (DIVERGENCES): each regex match is compared as "<masked>"
        for pattern in c.get("strip", []):
            es_body = re.sub(pattern, "", es_body)
        for pattern in c.get("mask", []):
            es_body, cz_body = re.sub(pattern, "<masked>", es_body), re.sub(pattern, "<masked>", cz_body)
        same = (es[0] == cz[0] and norm_location(es[1]) == norm_location(cz[1])
                and es_body == cz_body and es[3] == cz[3] and es[4] == cz[4])
        if same:
            ok += 1
            print(f"MATCH {es[0]} {label(c)}")
        else:
            print(f"DIFF  {label(c)}")
            if es_body != cz_body:
                at = next((i for i, (x, y) in enumerate(zip(es_body, cz_body)) if x != y), min(len(es_body), len(cz_body)))
                print(f"   first difference at {at}:\n     es: ...{es_body[max(0, at - 150):at + 250]}\n     cz: ...{cz_body[max(0, at - 150):at + 250]}")
            for name, r in (("es", es), ("cz", cz)):
                loc = (f" Location: {r[1]}" if r[1] else "") + (f" Allow: {r[3]}" if r[3] else "") + f" Content-Type: {r[4]}"
                print(f"   {name}[{r[0]}]{loc}: {norm(r[2])[:600]}")
    print(f"{path}: {ok}/{compared} byte-identical")
    return ok == 0 if expect_diff else ok == compared


if __name__ == "__main__":
    results = [run(p) for p in sys.argv[1:]]
    sys.exit(0 if all(results) else 1)
