# SPDX-License-Identifier: AGPL-3.0-only
# Method: original (test corpus generator)
#
# Write-path oracle corpus (TESTING L2): a mapping covering every field type
# and parameter the Rust document parser supports, and a _bulk body of N
# documents with explicit ids. Index it into ES (1 shard, refresh off, flush)
# and with es-index-build; the TermsDump of both shards must be identical.
#
#   python gen_write_corpus.py <out-dir> [num_docs] [seed]
# writes <out-dir>/mapping.json and <out-dir>/bulk.ndjson

import json
import os
import random
import sys

MAPPING = {
    "dynamic": "strict",
    "properties": {
        "title": {"type": "text", "fields": {"raw": {"type": "keyword", "ignore_above": 20}}},
        "body": {"type": "text"},
        "body_nonorms": {"type": "text", "norms": False},
        "body_gap": {"type": "text", "position_increment_gap": 7},
        "stored_text": {"type": "text", "store": True},
        "tag": {"type": "keyword"},
        "tag_stored": {"type": "keyword", "store": True},
        "tag_nodv": {"type": "keyword", "doc_values": False},
        "tag_noindex": {"type": "keyword", "index": False},
        "tag_norms": {"type": "keyword", "norms": True},
        "status": {"type": "keyword", "null_value": "NULL"},
        "count": {"type": "long"},
        "count_stored": {"type": "long", "store": True},
        "count_nodv": {"type": "long", "doc_values": False},
        "size": {"type": "integer"},
        "small": {"type": "short"},
        "tiny": {"type": "byte", "ignore_malformed": True},
        "ts": {"type": "date"},
        "ts_stored": {"type": "date", "store": True},
        "flag": {"type": "boolean"},
        "flag_stored": {"type": "boolean", "store": True, "doc_values": False},
        "user": {"properties": {
            "name": {"type": "keyword"},
            "age": {"type": "integer"},
            "bio": {"type": "text"},
        }},
        "loose": {"type": "object", "dynamic": False, "properties": {"known": {"type": "keyword"}}},
    },
}

WORDS = [
    "the", "quick", "brown", "fox", "jumps", "over", "lazy", "dog", "Elastic", "search",
    "Lucene", "index", "shard", "segment", "posting", "norm", "café", "naïve", "Größe",
    "日本語", "テキスト", "中文", "한국어", "Привет", "мир", "😀", "e-mail", "user@example.com",
    "https://example.org/a/b?c=d", "3.14", "2026", "co-operate", "don't", "U.S.A.", "x_y",
    "AT&T", "C++", "#hash", "1,000", "–dash", "ﬁ", "İstanbul", "ǅ", "ΣΊΣΥΦΟΣ",
]


def sentence(r, n):
    words = [r.choice(WORDS) for _ in range(n)]
    if r.random() < 0.05:
        words.append("a" * r.randint(250, 600))  # longer than max_token_length
    s = " ".join(words)
    if s and r.random() < 0.3:
        s = s[0].upper() + s[1:] + r.choice([".", "!", "?", "..."])
    return s


def maybe_array(r, gen, p=0.2):
    if r.random() < p:
        return [gen() for _ in range(r.randint(0, 4))]
    return gen()


def date_value(r):
    k = r.random()
    if k < 0.3:
        return "20%02d-%02d-%02d" % (r.randint(0, 30), r.randint(1, 12), r.randint(1, 28))
    if k < 0.55:
        return "20%02d-%02d-%02dT%02d:%02d:%02d.%03dZ" % (
            r.randint(0, 30), r.randint(1, 12), r.randint(1, 28),
            r.randint(0, 23), r.randint(0, 59), r.randint(0, 59), r.randint(0, 999))
    if k < 0.65:
        return "2026-12-16T10:11:12%+03d:00" % r.randint(-11, 12)
    if k < 0.85:
        return r.randint(1_000_000_000_000, 2_000_000_000_000)  # epoch millis, LONG token
    if k < 0.95:
        return r.randint(-2_000_000_000, 2_000_000_000)  # INT token: text path
    return str(r.randint(0, 4_000_000_000_000))  # epoch millis string


def number_value(r, lo, hi):
    k = r.random()
    v = r.randint(lo, hi)
    if k < 0.7:
        return v
    if k < 0.8:
        return str(v)
    if k < 0.9:
        return v + 0.75 if v < hi else v - 0.25  # coerced (truncated)
    return "%d.5" % v if v < hi and v >= 0 else str(v)


def doc(r, i):
    d = {}

    def put(name, gen, p):
        if r.random() < p:
            d[name] = gen()

    put("title", lambda: sentence(r, r.randint(1, 5)), 0.9)
    put("body", lambda: maybe_array(r, lambda: sentence(r, r.randint(0, 60))), 0.8)
    put("body_nonorms", lambda: sentence(r, r.randint(1, 30)), 0.5)
    put("body_gap", lambda: [sentence(r, r.randint(1, 4)) for _ in range(r.randint(1, 3))], 0.4)
    put("stored_text", lambda: sentence(r, r.randint(1, 8)), 0.4)
    put("tag", lambda: maybe_array(r, lambda: r.choice(WORDS), 0.4), 0.85)
    put("tag_stored", lambda: maybe_array(r, lambda: r.choice(WORDS)), 0.5)
    put("tag_nodv", lambda: r.choice(WORDS), 0.5)
    put("tag_noindex", lambda: r.choice(WORDS), 0.5)
    put("tag_norms", lambda: maybe_array(r, lambda: r.choice(WORDS), 0.5), 0.5)
    put("status", lambda: r.choice(["open", "closed", None, "", None]), 0.6)
    put("count", lambda: maybe_array(r, lambda: number_value(r, -10**15, 10**15)), 0.8)
    put("count_stored", lambda: number_value(r, -10**12, 10**12), 0.5)
    put("count_nodv", lambda: number_value(r, 0, 1000), 0.5)
    put("size", lambda: number_value(r, -2**31, 2**31 - 1), 0.7)
    put("small", lambda: maybe_array(r, lambda: number_value(r, -2**15, 2**15 - 1)), 0.6)
    put("tiny", lambda: r.choice([r.randint(-128, 127), r.randint(-128, 127), 300, "abc", None]), 0.6)
    put("ts", lambda: maybe_array(r, lambda: date_value(r), 0.15), 0.85)
    put("ts_stored", lambda: date_value(r), 0.5)
    put("flag", lambda: r.choice([True, False, "true", "false", ""]), 0.7)
    put("flag_stored", lambda: r.choice([True, False]), 0.5)
    k = r.random()
    if k < 0.3:
        d["user"] = {"name": r.choice(WORDS), "age": r.randint(0, 99), "bio": sentence(r, r.randint(1, 10))}
    elif k < 0.45:
        d["user"] = [{"name": r.choice(WORDS)}, {"name": r.choice(WORDS), "age": r.randint(0, 99)}]
    elif k < 0.6:
        d["user.name"] = r.choice(WORDS)
        d["user.bio"] = sentence(r, 3)
    if r.random() < 0.3:
        d["loose"] = {"known": r.choice(WORDS), "unknown": r.randint(0, 9), "deep": {"x": "y"}}
    items = list(d.items())
    r.shuffle(items)  # field order in JSON drives field numbering
    return dict(items)


def main():
    out = sys.argv[1]
    n = int(sys.argv[2]) if len(sys.argv) > 2 else 2000
    seed = int(sys.argv[3]) if len(sys.argv) > 3 else 1
    r = random.Random(seed)
    os.makedirs(out, exist_ok=True)
    with open(os.path.join(out, "mapping.json"), "w", encoding="utf-8", newline="\n") as f:
        json.dump(MAPPING, f)
    with open(os.path.join(out, "bulk.ndjson"), "w", encoding="utf-8", newline="\n") as f:
        for i in range(n):
            f.write(json.dumps({"index": {"_id": "d%d" % i}}) + "\n")
            sep = r.choice([(",", ":"), (", ", ": ")])
            f.write(json.dumps(doc(r, i), ensure_ascii=r.random() < 0.5, separators=sep) + "\n")


if __name__ == "__main__":
    main()
