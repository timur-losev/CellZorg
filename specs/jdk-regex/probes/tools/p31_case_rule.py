# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box probe driver for specs/jdk-regex.
# p31: which rule decides case-insensitive membership under i / iu / iU / U
# for (1) a literal character, (2) a one-member class [p], (3) a range
# [lo-hi], (4) a back reference.  Stages: exhaustive find() scans over
# 0..10FFFF for the member/range matrix and its negations; back references;
# a broad iu test over ~3000 case-related code points (literal, [p], [p-p],
# [p-(p+1)]); every 0x100-wide range of planes 0-1; a few multi-item classes.
# Candidate rules built from the simple case mappings (tables/to_upper.tsv,
# tables/to_lower.tsv, Character.toTitleCase(char) measured here) are scored
# against all of it.  Python's unicodedata is used only to choose probe inputs
# and to model the (rejected) case-folding candidates.
# Writes probes/p31_case_rule.txt (see tables.md section 9).
# Requests go only to POST /_scripts/painless/_execute on 127.0.0.1:9250.
# No JDK or Elasticsearch source consulted.
#
# Usage: python -I p31_case_rule.py [--cached]
#   --cached re-uses the raw measurements saved in the scratch cache file
#   (P31_CACHE environment variable, default ./p31_cache.json in the CWD).
import json
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from p30_lib import chunks, run, jvm_info, read_tsv, PROBES  # noqa: E402

CACHE = os.environ.get("P31_CACHE", os.path.abspath("p31_cache.json"))
OUTFILE = os.path.join(PROBES, "p31_case_rule.txt")

CLASSES = [
    ("k", [0x6B, 0x4B, 0x212A]),
    ("s", [0x73, 0x53, 0x17F]),
    ("i", [0x69, 0x49, 0x130, 0x131]),
    ("sigma", [0x3C3, 0x3A3, 0x3C2]),
    ("theta", [0x3B8, 0x398, 0x3D1, 0x3F4]),
    ("iota", [0x3B9, 0x399, 0x345, 0x1FBE]),
    ("a-ring", [0xE5, 0xC5, 0x212B]),
    ("dz", [0x1C4, 0x1C5, 0x1C6]),
    ("mu", [0xB5, 0x3BC, 0x39C]),
    ("s-dot", [0x1E61, 0x1E60, 0x1E9B]),
    ("deseret", [0x10428, 0x10400]),
    ("sharp-s", [0xDF, 0x1E9E]),
]
MEMBERS = [m for _, ms in CLASSES for m in ms]

# Ranges requested by the task, then extra ones added to separate candidate
# rules (pattern-side expansion vs. input-side mapping, ASCII vs. not).
RANGES_ASKED = [(0x41, 0x5A), (0x61, 0x7A), (0x4B, 0x4B), (0x6B, 0x6B), (0x4A, 0x4C), (0x6A, 0x6C),
                (0x2129, 0x212B), (0x100, 0x17F), (0x390, 0x3FF), (0x1F00, 0x1FFF), (0x52, 0x54),
                (0x72, 0x74), (0x130, 0x131), (0x48, 0x4A), (0x68, 0x6A)]
RANGES_EXTRA = [(0x212A, 0x212B), (0x212A, 0x212C), (0x2126, 0x212B), (0x2126, 0x2126),
                (0x17F, 0x17F), (0x17E, 0x180), (0x131, 0x131), (0x130, 0x130),
                (0x3C2, 0x3C2), (0x3C2, 0x3C3), (0x3D1, 0x3D1), (0x3D0, 0x3D2), (0x3F4, 0x3F4),
                (0x3F0, 0x3F5), (0x345, 0x345), (0x344, 0x346), (0x1FBE, 0x1FBE), (0x1FBD, 0x1FBF),
                (0x1C4, 0x1C4), (0x1C5, 0x1C5), (0x1C6, 0x1C6), (0x1C5, 0x1C6), (0x1C4, 0x1C5),
                (0xB5, 0xB5), (0xB0, 0xBF), (0x1E9B, 0x1E9B), (0x1E9A, 0x1E9C), (0x1E9E, 0x1E9E),
                (0xDF, 0xDF), (0xC0, 0xFF), (0xC0, 0xDE), (0xE0, 0xFE), (0x10400, 0x10427),
                (0x10428, 0x1044F), (0x10400, 0x1044F), (0x391, 0x3A9), (0x3B1, 0x3C9), (0x2C00, 0x2C5F),
                (0x24B6, 0x24CF), (0x24D0, 0x24E9), (0x2160, 0x216F), (0x2170, 0x217F), (0xFF21, 0xFF3A),
                (0x5A, 0x61), (0x7A, 0x7F), (0x0, 0x40), (0x10A0, 0x10C5), (0x13A0, 0x13F5), (0xAB70, 0xABBF),
                (0x1E900, 0x1E921), (0x1F80, 0x1F8F), (0x1F88, 0x1F8F), (0x1F80, 0x1F87), (0x1FB3, 0x1FB3),
                (0x1FBC, 0x1FBC), (0x10D0, 0x10FF), (0x1C90, 0x1CBF)]
RANGES = RANGES_ASKED + RANGES_EXTRA
FLAGS = ["iu", "i", "iU", "U"]
BROAD_FLAGS = ["iu"]
NEG_RANGES = [(0x41, 0x5A), (0x61, 0x7A), (0x2129, 0x212B), (0x100, 0x17F), (0x6B, 0x6B), (0x4B, 0x4B),
              (0x212A, 0x212B), (0x130, 0x131), (0x390, 0x3FF), (0x1F00, 0x1FFF)]


def x(cp):
    return "\\x{%X}" % cp


def rng_lit(lo, hi):
    def one(c):
        if 0x41 <= c <= 0x5A or 0x61 <= c <= 0x7A:
            return chr(c)
        return x(c)
    return "[%s-%s]" % (one(lo), one(hi))


def positive_patterns():
    """(label, form, regex body, meta).  form: lit, cls, rng1, rng."""
    out = []
    for m in MEMBERS:
        out.append(("%s" % x(m), "lit", x(m), m))
        out.append(("[%s]" % x(m), "cls", "[%s]" % x(m), m))
        out.append(("[%s-%s]" % (x(m), x(m)), "rng1", "[%s-%s]" % (x(m), x(m)), (m, m)))
    for lo, hi in RANGES:
        out.append((rng_lit(lo, hi), "rng", rng_lit(lo, hi), (lo, hi)))
    return out


def negated_patterns():
    out = []
    for m in MEMBERS:
        out.append(("[^%s]" % x(m), "ncls", "[^%s]" % x(m), m))
    for lo, hi in NEG_RANGES:
        body = "[^" + rng_lit(lo, hi)[1:]
        out.append((body, "nrng", body, (lo, hi)))
    return out


SCAN_HEAD = r"""
StringBuilder sb = new StringBuilder();
for (int cp = params.lo; cp <= params.hi; ++cp) { if (cp < 0xD800 || cp > 0xDFFF) { sb.appendCodePoint(cp); } }
String s = sb.toString();
StringBuilder out = new StringBuilder();
"""

POS_BODY = r"""
for (int i = 0; i < ps.size(); ++i) {
  def m = ps[i].matcher(s); int n = 0;
  while (n < 6000 && m.find()) {
    int c = s.codePointAt(m.start());
    out.append(Integer.toHexString(c));
    if (m.end() - m.start() != Character.charCount(c)) { out.append('!'); }
    out.append(','); n++;
  }
  if (n >= 6000) { out.append('OVER'); }
  out.append('|');
}
return out.toString();
"""

NEG_BODY = r"""
for (int i = 0; i < ps.size(); ++i) {
  out.append(ps[i].matcher(s).replaceAll('')).append(params.sep);
}
return out.toString();
"""

PAIR_BODY = r"""
def m = PAT.matcher(params.s);
StringBuilder out = new StringBuilder(); int n = 0;
while (n < 20000 && m.find()) {
  out.append(Integer.toHexString(params.s.codePointBefore(m.end()))).append(','); n++;
}
return out.toString();
"""

TITLE_SRC = r"""
StringBuilder sb = new StringBuilder();
for (int cp = 0; cp < 0x10000; ++cp) {
  int t = (int)Character.toTitleCase((char)cp);
  int u = (int)Character.toUpperCase((char)cp);
  if (t != u) { sb.append(Integer.toHexString(cp)).append(':').append(Integer.toHexString(t)).append(':').append(Integer.toHexString(u)).append(';'); }
}
return sb.toString();
"""


def plist(pats, flag):
    return "def ps = [" + ", ".join("/%s/%s" % (p[2], flag) for p in pats) + "];\n"


def parse_pos(res, n):
    parts = res.split("|")
    assert parts[-1] == "" and len(parts) == n + 1, (len(parts), n)
    out = []
    for p in parts[:-1]:
        if "OVER" in p:
            raise RuntimeError("too many matches")
        cps = []
        for t in p.split(","):
            if not t:
                continue
            if t.endswith("!"):
                raise RuntimeError("odd match length at %s" % t)
            cps.append(int(t, 16))
        out.append(cps)
    return out


def probe_domain(universe):
    """Inputs for the broad test: the cased universe (code points with a
    simple upper, lower or title mapping, and their images), plus code points
    that Python's unicodedata (only used to choose probe inputs) gives a
    non-trivial casefold() or a singleton canonical decomposition (CJK
    compatibility ideographs excluded)."""
    import unicodedata
    dom = set(universe)
    for cp in range(0x110000):
        if 0xD800 <= cp <= 0xDFFF or 0xF900 <= cp <= 0xFAFF or 0x2F800 <= cp <= 0x2FA1F:
            continue
        ch = chr(cp)
        d = unicodedata.decomposition(ch)
        if ch.casefold() != ch or (d and not d.startswith("<") and len(d.split()) == 1):
            dom.add(cp)
    dom.discard(0x23)
    return sorted(dom)


def scan_stage(raw, flag):
    pos = positive_patterns()
    neg = negated_patterns()
    sets = [[] for _ in pos]
    nsets = [[] for _ in neg]
    src_pos = plist(pos, flag) + SCAN_HEAD + POS_BODY
    src_neg = plist(neg, flag) + SCAN_HEAD + NEG_BODY
    for lo, hi in chunks():
        res = run(src_pos, {"lo": lo, "hi": hi})
        for i, cps in enumerate(parse_pos(res, len(pos))):
            sets[i].extend(cps)
        res = run(src_neg, {"lo": lo, "hi": hi, "sep": "\u0001"})
        parts = res.split("\u0001")
        assert len(parts) == len(neg) + 1
        for i, p in enumerate(parts[:-1]):
            nsets[i].extend(ord(ch) for ch in p)  # json decoding joins surrogate pairs
        sys.stderr.write("%s chunk %X done\n" % (flag, lo))
    raw["pos"][flag] = sets
    raw["neg"][flag] = nsets


def pair_stage(raw, flag, universe):
    # back reference (.)\1: c1 c2 '#' triples, c2 over the cased universe
    src_pair = PAIR_BODY.replace("PAT", "/(.)\\1/" + flag)
    raw["pair"][flag] = {}
    for c1 in MEMBERS:
        s = "".join(chr(c1) + chr(c2) + "#" for c2 in universe if c2 != 0x23)
        res = run(src_pair, {"s": s})
        raw["pair"][flag]["%X" % c1] = [int(t, 16) for t in res.split(",") if t]
    # (\x{m})\1: group bound to a literal, first char any member of m's
    # class, second char any member of any class
    raw["litpair"][flag] = {}
    lps = [("(%s)\\1" % x(m), m) for m in MEMBERS]
    src_lp = ("def ps = [" + ", ".join("/%s/%s" % (p[0], flag) for p in lps) + "];\n" +
              r"""
StringBuilder out = new StringBuilder();
for (int i = 0; i < ps.size(); ++i) {
  List l = params.ins[i];
  for (int j = 0; j < l.size(); ++j) { out.append(ps[i].matcher(l[j]).matches() ? '1' : '0'); }
  out.append('|');
}
return out.toString();
""")
    ins = []
    for _, m in lps:
        cls = [ms for _, ms in CLASSES if m in ms][0]
        ins.append([chr(a) + chr(b) for a in cls for b in MEMBERS])
    res = run(src_lp, {"ins": ins})
    parts = res.split("|")
    for k, (label, m) in enumerate(lps):
        cls = [ms for _, ms in CLASSES if m in ms][0]
        bits = parts[k]
        pairs = [(a, b) for a in cls for b in MEMBERS]
        raw["litpair"][flag]["%X" % m] = [[a, b] for (a, b), bit in zip(pairs, bits) if bit == "1"]


BROAD_FORMS = ["lit", "cls", "rng1", "rng2"]


def broad_stage(raw, flag, dom):
    """Every code point p of the probe domain as \\x{p}, [\\x{p}], [p-p] and
    the two-element range [p-(p+1)], each scanned with find() over the probe
    domain plus every p+1.  A code point outside the domain has no simple
    mapping and no casefold, so it can only match a pattern that contains it."""
    seq = sorted(set(dom) | {c + 1 for c in dom if c + 1 <= 0x10FFFF and not 0xD800 <= c + 1 <= 0xDFFF} - {0x23})
    useq = "".join(chr(c) for c in seq)
    res_all = {f: {} for f in BROAD_FORMS}
    for form in BROAD_FORMS:
        for k in range(0, len(dom), 400):
            part = dom[k:k + 400]
            if form == "lit":
                bodies = [x(c) for c in part]
            elif form == "cls":
                bodies = ["[%s]" % x(c) for c in part]
            elif form == "rng1":
                bodies = ["[%s-%s]" % (x(c), x(c)) for c in part]
            else:
                bodies = ["[%s-%s]" % (x(c), x(c + 1)) for c in part]
            src = ("def ps = [" + ", ".join("/%s/%s" % (b, flag) for b in bodies) + "];\n" +
                   "String s = params.s;\nStringBuilder out = new StringBuilder();\n" + POS_BODY)
            res = run(src, {"s": useq})
            for c, cps in zip(part, parse_pos(res, len(part))):
                res_all[form]["%X" % c] = cps
            sys.stderr.write("broad %s %s %d done\n" % (flag, form, k))
    raw["broad"][flag] = {"domain": seq, "sets": res_all}


BLOCK_SRC_TAIL = r"""
for (int i = 0; i < ps.size(); ++i) {
  int lo = params.los[i]; int hi = params.his[i];
  def m = ps[i].matcher(s); int inside = 0; int n = 0;
  while (n < 3000 && m.find()) {
    int c = s.codePointAt(m.start());
    if (m.end() - m.start() != Character.charCount(c)) { out.append('!'); }
    if (c >= lo && c <= hi) { inside++; } else { out.append(Integer.toHexString(c)).append(','); n++; }
  }
  if (n >= 3000) { out.append('OVER'); }
  out.append('=').append(inside).append('|');
}
return out.toString();
"""


def block_stage(raw, flag):
    """Every 0x100-wide range [lo-hi] of planes 0 and 1 (surrogate rows
    skipped) scanned over every code point of planes 0 and 1.  Reports the
    matches outside the range and the count of matches inside it.  (Case
    mappings exist only in planes 0 and 1.)"""
    blocks = [(b, b + 0xFF) for b in range(0, 0x20000, 0x100) if not 0xD800 <= b <= 0xDFFF]
    out = {"%X" % b[0]: {"outside": [], "inside": 0} for b in blocks}
    for k in range(0, len(blocks), 128):
        part = blocks[k:k + 128]
        src = ("def ps = [" + ", ".join("/[%s-%s]/%s" % (x(a), x(b), flag) for a, b in part) + "];\n" +
               SCAN_HEAD + BLOCK_SRC_TAIL)
        for lo, hi in [(0, 0xFFFF), (0x10000, 0x1FFFF)]:
            res = run(src, {"lo": lo, "hi": hi, "los": [a for a, _ in part], "his": [b for _, b in part]})
            items = res.split("|")
            assert len(items) == len(part) + 1
            for (a, b), it in zip(part, items):
                if "!" in it or "OVER" in it:
                    raise RuntimeError("block %X: %s" % (a, it[:80]))
                body, inside = it.split("=")
                out["%X" % a]["outside"].extend(int(t, 16) for t in body.split(",") if t)
                out["%X" % a]["inside"] += int(inside)
        sys.stderr.write("blocks %d done\n" % k)
    raw["blocks"] = {"flag": flag, "sets": out}


PAIR2_SRC = r"""
def m = PAT.matcher(params.s);
StringBuilder out = new StringBuilder(); int n = 0;
while (n < 60000 && m.find()) {
  out.append(Integer.toHexString(params.s.codePointAt(m.start()))).append(':')
     .append(Integer.toHexString(params.s.codePointBefore(m.end()))).append(','); n++;
}
return out.toString();
"""


def pair2_stage(raw, flag, dom):
    """Back reference (.)\\1 for every c1 of the probe domain against every c2
    that any candidate rule could relate to c1 (same lowercase-of-uppercase,
    same Python casefold, or any simple mapping of c1 or of c2 equal), as
    c1 c2 '#' triples.  Pairs (c1, c2) that matched are recorded."""
    up = {int(a, 16): int(b, 16) for a, b in read_tsv("to_upper.tsv")}
    lo = {int(a, 16): int(b, 16) for a, b in read_tsv("to_lower.tsv")}
    U = lambda c: up.get(c, c)  # noqa: E731
    L = lambda c: lo.get(c, c)  # noqa: E731
    keys = {}
    for c in dom:
        for kk in {("lu", L(U(c))), ("ul", U(L(c))), ("u", U(c)), ("l", L(c)), ("cf", chr(c).casefold())}:
            keys.setdefault(kk, set()).add(c)
    triples = []
    for c1 in dom:
        cands = set()
        for kk in {("lu", L(U(c1))), ("ul", U(L(c1))), ("u", U(c1)), ("l", L(c1)), ("cf", chr(c1).casefold())}:
            cands |= keys.get(kk, set())
        for c2 in sorted(cands):
            triples.append(chr(c1) + chr(c2) + "#")
    got = []
    src = PAIR2_SRC.replace("PAT", "/(.)\\1/" + flag)
    for k in range(0, len(triples), 8000):
        res = run(src, {"s": "".join(triples[k:k + 8000])})
        got.extend([int(a, 16), int(b, 16)] for a, b in (t.split(":") for t in res.split(",") if t))
    raw["pair2"] = {"flag": flag, "tested": len(triples), "pairs": got,
                    "triples": ["%X.%X" % (ord(t[0]), ord(t[1])) for t in triples]}


# Classes with several items: (body, items) where items are ("m", cp) members,
# ("r", lo, hi) ranges, ("and", [items], [items]) intersections, ("not", [items]).
MIXED = [
    ("[\\x{4B}a]", [("m", 0x4B), ("m", 0x61)]),
    ("[a\\x{4B}]", [("m", 0x61), ("m", 0x4B)]),
    ("[\\x{130}\\x{131}]", [("m", 0x130), ("m", 0x131)]),
    ("[\\x{3D1}z]", [("m", 0x3D1), ("m", 0x7A)]),
    ("[K-Kk]", [("r", 0x4B, 0x4B), ("m", 0x6B)]),
    ("[kK-K]", [("m", 0x6B), ("r", 0x4B, 0x4B)]),
    ("[K-K\\x{4B}]", [("r", 0x4B, 0x4B), ("m", 0x4B)]),
    ("[\\x{398}-\\x{398}\\x{3D1}]", [("r", 0x398, 0x398), ("m", 0x3D1)]),
    ("[\\x{2129}-\\x{212B}z]", [("r", 0x2129, 0x212B), ("m", 0x7A)]),
    ("[A-Z\\x{1FD3}]", [("r", 0x41, 0x5A), ("m", 0x1FD3)]),
    ("[[\\x{4B}]]", [("m", 0x4B)]),
    ("[[K-K]]", [("r", 0x4B, 0x4B)]),
    ("[\\x{4B}&&[K-K]]", [("and", [("m", 0x4B)], [("r", 0x4B, 0x4B)])]),
    ("[K-K&&\\x{212A}]", [("and", [("r", 0x4B, 0x4B)], [("m", 0x212A)])]),
    ("[A-Z&&[^K]]", [("and", [("r", 0x41, 0x5A)], [("not", [("m", 0x4B)])])]),
    ("[\\x{4B}\\x{4C}]", [("m", 0x4B), ("m", 0x4C)]),
    ("[\\x{49}-\\x{49}\\x{4B}-\\x{4B}]", [("r", 0x49, 0x49), ("r", 0x4B, 0x4B)]),
]


def mixed_stage(raw, flag, seq):
    useq = "".join(chr(c) for c in seq)
    src = ("def ps = [" + ", ".join("/%s/%s" % (b, flag) for b, _ in MIXED) + "];\n" +
           "String s = params.s;\nStringBuilder out = new StringBuilder();\n" + POS_BODY)
    res = run(src, {"s": useq})
    raw["mixed"] = {"flag": flag, "sets": parse_pos(res, len(MIXED))}


def save(raw):
    with open(CACHE, "w", encoding="utf-8") as f:
        json.dump(raw, f)


def measure(raw):
    """Fill in every stage missing from raw (a cache may hold some)."""
    if "jdk" not in raw:
        raw["jdk"] = jvm_info()
    if "title" not in raw:
        # toTitleCase(char) over the BMP
        raw["title"] = run(TITLE_SRC, {})
    for k in ("pos", "neg", "pair", "litpair", "broad"):
        raw.setdefault(k, {})
    universe = sorted(build_maps(raw["title"])[3])
    for flag in FLAGS:
        if flag not in raw["pos"]:
            scan_stage(raw, flag)
            save(raw)
        if flag not in raw["pair"]:
            pair_stage(raw, flag, universe)
            save(raw)
    dom = probe_domain(universe)
    for flag in BROAD_FLAGS:
        if flag not in raw["broad"] or "domain" not in raw["broad"][flag]:
            broad_stage(raw, flag, dom)
            save(raw)
    if "blocks" not in raw:
        block_stage(raw, "iu")
        save(raw)
    if "mixed" not in raw:
        mixed_stage(raw, "iu", raw["broad"]["iu"]["domain"])
        save(raw)
    if "pair2" not in raw:
        pair2_stage(raw, "iu", dom)
        save(raw)
    return raw


# ---------------------------------------------------------------- analysis

def build_maps(title_raw):
    up = {int(a, 16): int(b, 16) for a, b in read_tsv("to_upper.tsv")}
    lo = {int(a, 16): int(b, 16) for a, b in read_tsv("to_lower.tsv")}
    ti = {}
    for item in title_raw.split(";"):
        if not item:
            continue
        a, t, u = (int(v, 16) for v in item.split(":"))
        ti[a] = t
    universe = set(up) | set(up.values()) | set(lo) | set(lo.values()) | set(ti) | set(ti.values())
    universe |= set(MEMBERS)
    universe.discard(0x23)
    return up, lo, ti, universe


# Simple case folding is used only to model candidate rules.  It is not
# measurable through Painless; it is approximated from Python's unicodedata
# (casefold() when it gives one code point) plus the CaseFolding.txt status-S
# entries (public Unicode data), and falls back to the simple lowercase for
# code points Python's Unicode version does not know.
FOLD_S = {0x1E9E: 0xDF, 0x1FBC: 0x1FB3, 0x1FCC: 0x1FC3, 0x1FFC: 0x1FF3, 0x1FD3: 0x390, 0x1FE3: 0x3B0,
          0xFB05: 0xFB06}
for _b in (0x1F88, 0x1F98, 0x1FA8):
    for _i in range(8):
        FOLD_S[_b + _i] = _b - 8 + _i

# The fold alternates that change an outcome (derived from the data, see
# section 9 of tables.md): A(x) for the range rule.
FOLD_ALT_EFFECTIVE = {0x1FD3: 0x390, 0x1FE3: 0x3B0, 0xFB05: 0xFB06, 0x3D1: 0x3B8}


class Maps:
    def __init__(self, raw):
        import unicodedata
        self.up, self.lo, self.ti, self.universe = build_maps(raw["title"])
        self.ud = unicodedata
        self.inv_l, self.inv_u = {}, {}
        for a, b in self.lo.items():
            self.inv_l.setdefault(b, set()).add(a)
        for a, b in self.up.items():
            self.inv_u.setdefault(b, set()).add(a)

    def U(self, c):
        return self.up.get(c, c)

    def L(self, c):
        return self.lo.get(c, c)

    def T(self, c):
        return self.ti.get(c, self.U(c))

    def S(self, c):
        if c in FOLD_S:
            return FOLD_S[c]
        cf = chr(c).casefold()
        if len(cf) == 1:
            try:
                self.ud.name(chr(c))
                return ord(cf)
            except ValueError:
                return self.L(c) if cf == chr(c) else ord(cf)
        return c

    def A(self, c):
        """Fold alternate: the simple case folding when it is not the simple
        lowercase, else c itself."""
        s = self.S(c)
        return s if s != self.L(c) else c

    def with_u(self, v):
        """{c : U(c) == v}"""
        r = set(self.inv_u.get(v, ()))
        if self.U(v) == v:
            r.add(v)
        return r

    def with_l(self, v):
        r = set(self.inv_l.get(v, ()))
        if self.L(v) == v:
            r.add(v)
        return r

    def range_one(self, x, alt=True, t5=True):
        """Final range rule for one pattern code point x: the set of c with
        c == x, L(c) == x, U(c) == U(L(x)), c == A(x) or L(c) == A(x)."""
        r = {x} | self.with_l(x) | self.with_u(self.U(self.L(x)))
        if alt:
            a = FOLD_ALT_EFFECTIVE.get(x, x)
            r.add(a)
            if t5:
                r |= self.with_l(a)
        return r


def fmt(cps):
    return " ".join((".".join("%X" % v for v in c) if isinstance(c, tuple) else "%X" % c)
                    for c in sorted(set(cps)))


def runs_fmt(cps):
    cps = sorted(set(cps))
    out = []
    i = 0
    while i < len(cps):
        j = i
        while j + 1 < len(cps) and cps[j + 1] == cps[j] + 1:
            j += 1
        out.append("%X" % cps[i] if i == j else "%X-%X" % (cps[i], cps[j]))
        i = j + 1
    return " ".join(out) or "-"


def eq_rules(m):
    U, L = m.U, m.L
    return [
        ("E1 L(U(c)) == L(U(p))  [chosen]", lambda c, p: L(U(c)) == L(U(p))),
        ("E2 c==p || U(c)==U(p) || L(c)==L(p)", lambda c, p: c == p or U(c) == U(p) or L(c) == L(p)),
        ("E3 c==p || U(c)==U(p)", lambda c, p: c == p or U(c) == U(p)),
        ("E4 c==p || L(c)==L(p)", lambda c, p: c == p or L(c) == L(p)),
        ("E5 U(L(c)) == U(L(p))", lambda c, p: U(L(c)) == U(L(p))),
        ("E6 c==p || U(c)==p || L(c)==p", lambda c, p: c == p or U(c) == p or L(c) == p),
        ("E8 S(c) == S(p)  (simple case folding)", lambda c, p: m.S(c) == m.S(p)),
    ]


def rng_rules(m):
    U, L, T = m.U, m.L, m.T

    def inr(r, c):
        return r[0] <= c <= r[1]
    return [
        ("R1 in(c) || in(U(c)) || in(L(c))",
         lambda c, r: inr(r, c) or inr(r, U(c)) or inr(r, L(c))),
        ("R2 R1 || in(L(U(c)))",
         lambda c, r: inr(r, c) or inr(r, U(c)) or inr(r, L(c)) or inr(r, L(U(c)))),
        ("R3 R2 || in(U(L(c))) || in(T(c))",
         lambda c, r: (inr(r, c) or inr(r, U(c)) or inr(r, L(c)) or inr(r, L(U(c))) or inr(r, U(L(c)))
                       or inr(r, T(c)))),
        ("R4 exists x in r: L(U(x)) == L(U(c))  (range = union of literals)", None),
        ("R5 exists x in r: S(x) == S(c)  (case-folding closure)", None),
        ("R6 final without the fold alternates A", "noalt"),
        ("R7 final without L(c) == A(x)", "not5"),
        ("RF final: exists x in r: c==x || L(c)==x || U(c)==U(L(x)) || c==A(x) || L(c)==A(x)", "final"),
    ]


def predict_range(m, name, f, r, dom):
    lo_, hi_ = r
    if f in ("noalt", "not5", "final"):
        res = set()
        for x_ in range(lo_, hi_ + 1):
            if 0xD800 <= x_ <= 0xDFFF:
                continue
            res |= m.range_one(x_, alt=(f != "noalt"), t5=(f == "final"))
        return res
    if name.startswith("R4"):
        keys = {m.L(m.U(x_)) for x_ in range(lo_, hi_ + 1)}
        return {c for c in dom if m.L(m.U(c)) in keys} | set(range(lo_, hi_ + 1))
    if name.startswith("R5"):
        keys = {m.S(x_) for x_ in range(lo_, hi_ + 1)}
        return {c for c in dom if m.S(c) in keys} | set(range(lo_, hi_ + 1))
    return {c for c in dom if f(c, r)}


class Score:
    def __init__(self):
        self.d = {}

    def note(self, key, label, got, exp, dom):
        got_d = set(got) & dom
        exp = set(exp) & dom
        miss = sorted(exp - got_d)
        extra = sorted(got_d - exp)
        ent = self.d.setdefault(key, [0, 0, []])
        ent[1] += 1
        if miss or extra:
            ent[0] += 1
            if len(ent[2]) < 4:
                ent[2].append("%s: observed also %s; observed not %s" % (label, fmt(extra) or "-", fmt(miss) or "-"))


def analyse(raw):
    m = Maps(raw)
    U, L = m.U, m.L
    universe = m.universe
    bdom = set(raw["broad"]["iu"]["domain"])
    dom_all = universe | bdom
    pos = positive_patterns()
    neg = negated_patterns()
    sc = Score()
    out = []
    say = out.append
    say("# p31: case-insensitive membership (driver: probes/tools/p31_case_rule.py)")
    say("# Measured black-box on the ES 9.6.0 reference node via Painless; %s" % raw["jdk"])
    say("# Hex code points.  U/L = simple upper/lower mapping (tables/to_upper.tsv, to_lower.tsv);")
    say("# T = Character.toTitleCase(char) (section 0; T = U elsewhere); S = simple case folding")
    say("# (model only, see the driver); A(x) = S(x) when S(x) != L(x), else x.")
    say("")
    say("## 0. Character.toTitleCase(char) where it differs from toUpperCase(char), BMP (cp:title:upper)")
    say(" ".join(i for i in raw["title"].split(";") if i))
    say("")
    eqs = eq_rules(m)
    rngs = rng_rules(m)
    for flag in FLAGS:
        say("## 1[%s]. Every code point 0..10FFFF (surrogates excluded) matched by find() of /P/%s" % (flag, flag))
        say("# member: \\x{m} | [\\x{m}] | [\\x{m}-\\x{m}]  (one set shown when the forms agree)")
        sets = raw["pos"][flag]
        byk = {(p[1], p[3] if p[1] != "rng1" else p[3][0]): (p, s_) for p, s_ in zip(pos, sets)}
        for mm in MEMBERS:
            a, b, c = (sorted(set(byk[(f, mm)][1])) for f in ("lit", "cls", "rng1"))
            if a == b == c:
                say("%X: %s" % (mm, fmt(a)))
            else:
                say("%X: %s | %s | %s" % (mm, fmt(a), fmt(b), fmt(c)))
        for p, s_ in zip(pos, sets):
            if p[1] == "rng":
                say("/%s/%s  =>  %s" % (p[0], flag, runs_fmt(s_)))
        say("# negated: code points NOT matched by /[^...]/%s (== the positive set unless marked)" % flag)
        for (label, form, body, meta), cps in zip(neg, raw["neg"][flag]):
            if form == "ncls":
                k = [i for i, p in enumerate(pos) if p[1] == "cls" and p[3] == meta][0]
            else:
                k = [i for i, p in enumerate(pos) if p[1] == "rng" and p[3] == meta][0]
            same = set(cps) == set(sets[k])
            say("/%s/%s  =>  not matched: %s%s" % (label, flag, runs_fmt(cps), "" if same else
                                                     "   !! positive form differs: " + runs_fmt(sets[k])))
        say("# back reference /(.)\\1/%s on c1 c2, c2 over the cased universe (%d cps): c2 that match"
            % (flag, len(universe)))
        for c1 in MEMBERS:
            say("c1=%X: %s" % (c1, fmt(raw["pair"][flag]["%X" % c1])))
        say("# /(\\x{m})\\1/%s on a b, a in m's class, b in any class above: matching a.b" % flag)
        for mm in MEMBERS:
            say("(%s)\\1: %s" % (x(mm), " ".join("%X.%X" % (a, b) for a, b in raw["litpair"][flag]["%X" % mm])))
        say("")
        # scoring
        if flag in ("iu", "iU"):
            for p, s_ in zip(pos, sets):
                label, form, body, meta = p
                if form in ("lit", "cls"):
                    for name, f in eqs:
                        sc.note((flag, form, name), label, s_, {c for c in dom_all if f(c, meta)} | {meta}, dom_all)
                else:
                    r = meta
                    d = dom_all | set(range(r[0], r[1] + 1))
                    for name, f in rngs:
                        sc.note((flag, "rng" if form == "rng" else "rng1", name), label, s_,
                                predict_range(m, name, f, r, d), d)
            for c1 in MEMBERS:
                got = raw["pair"][flag]["%X" % c1]
                for name, f in eqs:
                    sc.note((flag, "backref", name), "(.)\\1 c1=%X" % c1, got,
                            {c for c in universe if f(c, c1)}, universe)
            # (\x{m})\1 on a.b: \1 compares b with the captured a
            for mm in MEMBERS:
                cls = [ms for _, ms in CLASSES if mm in ms][0]
                got = {(a, b_) for a, b_ in raw["litpair"][flag]["%X" % mm]}
                for name, f in eqs:
                    exp = {(a, b_) for a in cls for b_ in MEMBERS if f(a, mm) and f(b_, a)}
                    sc.note((flag, "litref", name), "(%s)\\1" % x(mm), got, exp, {(a, b_) for a in cls for b_ in MEMBERS})
        elif flag == "i":
            def asc(c):
                return c ^ 0x20 if (0x41 <= c <= 0x5A or 0x61 <= c <= 0x7A) else c
            for p, s_ in zip(pos, sets):
                label, form, body, meta = p
                if form in ("lit", "cls"):
                    exp = {meta, asc(meta)}
                else:
                    exp = {c for c in dom_all | set(range(meta[0], meta[1] + 1))
                           if meta[0] <= c <= meta[1] or meta[0] <= asc(c) <= meta[1]}
                sc.note(("i", form, "I1 c==p || ASCII-letter case toggle"), label, s_, exp,
                        dom_all | set(range(meta[0], meta[1] + 1)) if form not in ("lit", "cls") else dom_all)
            for c1 in MEMBERS:
                sc.note(("i", "backref", "I1 c==p || ASCII-letter case toggle"), "c1=%X" % c1,
                        raw["pair"]["i"]["%X" % c1], {c1, asc(c1)}, universe)
            for mm in MEMBERS:
                cls = [ms for _, ms in CLASSES if mm in ms][0]
                got = {(a, b_) for a, b_ in raw["litpair"]["i"]["%X" % mm]}
                exp = {(a, b_) for a in cls for b_ in MEMBERS if a in (mm, asc(mm)) and b_ in (a, asc(a))}
                sc.note(("i", "litref", "I1 c==p || ASCII-letter case toggle"), "(%s)\\1" % x(mm), got, exp,
                        {(a, b_) for a in cls for b_ in MEMBERS})
        else:
            for p, s_ in zip(pos, sets):
                label, form, body, meta = p
                exp = {meta} if form in ("lit", "cls") else set(range(meta[0], meta[1] + 1))
                sc.note(("U", form, "N1 no folding (c == p / in range)"), label, s_, exp,
                        dom_all | exp)
            for c1 in MEMBERS:
                sc.note(("U", "backref", "N1 no folding (c == p / in range)"), "c1=%X" % c1,
                        raw["pair"]["U"]["%X" % c1], {c1}, universe)
    for a, b in (("iu", "iU"),):
        d1 = [p[0] for p, s1, s2 in zip(pos, raw["pos"][a], raw["pos"][b]) if set(s1) != set(s2)]
        d2 = [p[0] for p, s1, s2 in zip(neg, raw["neg"][a], raw["neg"][b]) if set(s1) != set(s2)]
        d3 = [c for c in MEMBERS if raw["pair"][a]["%X" % c] != raw["pair"][b]["%X" % c]]
        say("## 2. %s vs %s: differing positive patterns: %s; negated: %s; back references: %s"
            % (a, b, ", ".join(d1) or "none", ", ".join(d2) or "none", ", ".join("%X" % c for c in d3) or "none"))
        say("")
    # broad
    b = raw["broad"]["iu"]["sets"]
    dseq = set(raw["broad"]["iu"]["domain"])
    say("## 3. Broad iu: every code point p of the probe domain (%d cps: simple mappings, Python casefold,"
        % len(raw["broad"]["iu"]["sets"]["lit"]))
    say("# singleton decompositions) as \\x{p} | [\\x{p}] | [p-p] | [p-(p+1)], scanned over %d cps." % len(dseq))
    say("# A dash means the same set as the previous column.  Rows where every set is {p} (or {p,p+1}) are omitted.")
    omitted = 0
    for k in sorted(b["lit"], key=lambda t: int(t, 16)):
        p_ = int(k, 16)
        cols = [sorted(set(b[f][k])) for f in BROAD_FORMS]
        if cols[0] == cols[1] == cols[2] == [p_] and cols[3] == sorted({p_, p_ + 1}):
            omitted += 1
            continue
        txt = [fmt(cols[0])]
        for i in range(1, 4):
            txt.append("-" if cols[i] == cols[i - 1] else fmt(cols[i]))
        say("%X: %s" % (p_, " | ".join(txt)))
        lit, cls_, r1, r2 = cols
        for name, f in eqs:
            exp = {c for c in dseq if f(c, p_)}
            sc.note(("iu-broad", "lit", name), "\\x{%X}" % p_, lit, exp, dseq)
            sc.note(("iu-broad", "cls", name), "[\\x{%X}]" % p_, cls_, exp, dseq)
        for name, f in rngs:
            for form, r, got in (("rng1", (p_, p_), r1), ("rng2", (p_, p_ + 1), r2)):
                if name.startswith("R4") or name.startswith("R5") or f in ("noalt", "not5", "final"):
                    exp = predict_range(m, name, f, r, dseq)
                else:
                    exp = {c for c in dseq if f(c, r)}
                sc.note(("iu-broad", form, name), "[%X-%X]" % r, got, exp, dseq)
    say("(%d rows omitted)" % omitted)
    say("")
    # blocks
    bl = raw["blocks"]["sets"]
    say("## 4. Block ranges /[lo-(lo+FF)]/iu over planes 0-1: matches outside the range; '!!' marks a")
    say("# difference from the final range rule RF (union over x in the range); inside = matches inside.")
    nb = 0
    for k in sorted(bl, key=lambda t: int(t, 16)):
        lo_ = int(k, 16)
        hi_ = lo_ + 0xFF
        got = set(bl[k]["outside"])
        exp = set()
        for x_ in range(lo_, hi_ + 1):
            exp |= m.range_one(x_)
        exp = {c for c in exp if not lo_ <= c <= hi_}
        n_in = sum(1 for c in range(lo_, hi_ + 1) if not 0xD800 <= c <= 0xDFFF)
        flag_ = ""
        if got != exp or bl[k]["inside"] != n_in:
            nb += 1
            flag_ = "   !! rule-only %s; observed-only %s; inside %d of %d" % (
                fmt(exp - got) or "-", fmt(got - exp) or "-", bl[k]["inside"], n_in)
        if got or flag_:
            say("[%X-%X]: %s%s" % (lo_, hi_, fmt(got), flag_))
        sc.d.setdefault(("iu-blocks", "rng", "RF final"), [0, 0, []])
        sc.d[("iu-blocks", "rng", "RF final")][1] += 1
        if flag_:
            sc.d[("iu-blocks", "rng", "RF final")][0] += 1
    say("(blocks that differ from RF: %d; blocks with no outside match are omitted)" % nb)
    say("")
    # mixed classes
    say("## 4b. Classes with several items, /P/iu scanned over the broad input set; '!!' marks a difference")
    say("# from: member -> L(U) class (E1), range -> RF, items united, && intersected, [^..] complemented.")
    seqset = set(raw["broad"]["iu"]["domain"])

    def item_set(it):
        if it[0] == "m":
            return {c for c in seqset if L(U(c)) == L(U(it[1]))} | {it[1]}
        if it[0] == "r":
            return predict_range(m, "RF", "final", (it[1], it[2]), seqset) & seqset
        if it[0] == "and":
            a_ = set().union(*[item_set(i_) for i_ in it[1]])
            b_ = set().union(*[item_set(i_) for i_ in it[2]])
            return a_ & b_
        if it[0] == "not":
            return seqset - set().union(*[item_set(i_) for i_ in it[1]])
    nmix = 0
    for (body, items), got in zip(MIXED, raw["mixed"]["sets"]):
        exp = set().union(*[item_set(i_) for i_ in items]) & seqset
        g = set(got) & seqset
        mark = "" if g == exp else "   !! rule-only %s; observed-only %s" % (fmt(exp - g) or "-", fmt(g - exp) or "-")
        if mark:
            nmix += 1
        say("/%s/iu  =>  %s%s" % (body, runs_fmt(got), mark))
    sc.d[("iu-mixed", "class", "items united (E1 members, RF ranges)")] = [nmix, len(MIXED), []]
    say("")
    # pair2
    p2 = raw["pair2"]
    say("## 5. Broad back reference /(.)\\1/iu: %d candidate pairs c1.c2 tested (c2 = every code point that"
        % p2["tested"])
    say("# shares L(U), U(L), U, L or Python casefold with c1).  Pairs that matched although c1 != c2:")
    got = {(a, b_) for a, b_ in p2["pairs"]}
    tested = {tuple(int(v, 16) for v in t.split(".")) for t in p2["triples"]}
    say(" ".join("%X.%X" % pr for pr in sorted(got) if pr[0] != pr[1]))
    for name, f in eqs:
        exp = {pr for pr in tested if f(pr[1], pr[0])}
        miss = sorted(exp - got)
        extra = sorted(got - exp)
        ent = sc.d.setdefault(("iu-broad", "backref", name), [0, 0, []])
        ent[1] += len(tested)
        ent[0] += len(miss) + len(extra)
        if miss or extra:
            ent[2].append("pairs observed but not predicted: %s; predicted but not observed: %s" % (
                " ".join("%X.%X" % pr for pr in extra[:8]) or "-", " ".join("%X.%X" % pr for pr in miss[:8]) or "-"))
    say("")
    # the rule restated per input code point (tables.md section 9)
    odd = sorted(c for c in universe if U(L(c)) != U(c))
    say("## 6a. Code points with U(L(c)) != U(c) ('irregular uppercase'): %s" % fmt(odd))
    k1 = {}
    for c in universe:
        k1.setdefault(L(U(c)), set()).add(c)
    alt_in = {}
    for a, t in FOLD_ALT_EFFECTIVE.items():
        alt_in.setdefault(t if t != 0x3B8 else 0x3F4, set()).add(a)

    def per_input(c, x_):
        if U(L(c)) == U(c):
            ok = x_ in k1.get(L(U(c)), {c})
        else:
            ok = x_ == c or x_ == L(c)
        return ok or x_ in alt_in.get(c, ())
    bad = 0
    for x_ in dseq:
        rf = m.range_one(x_)
        for c in dseq:
            if (c in rf) != per_input(c, x_):
                bad += 1
    say("## 6b. Per-input restatement of RF (regular c: range meets c's class; irregular c: c or L(c) in range;")
    say("# plus 390<-1FD3, 3B0<-1FE3, FB06<-FB05, 3F4<-3D1) differs from RF on %d of %d (c, x) pairs" % (bad, len(dseq) ** 2))
    say("")
    say("## 6. Rule scores: flag, form, rule -> patterns (or pairs) that disagree / tested; first counterexamples")
    for key in sorted(sc.d):
        bad, tot, ex = sc.d[key]
        say("%-10s %-8s %-84s %5d / %5d" % (key[0], key[1], key[2], bad, tot))
        for e in ex:
            say("      " + e)
    txt = "\n".join(out) + "\n"
    with open(OUTFILE, "wb") as f:
        f.write(txt.encode("utf-8"))
    sys.stdout.write("wrote %s (%d lines)\n" % (OUTFILE, len(out)))


def main():
    raw = {}
    if "--cached" in sys.argv and os.path.exists(CACHE):
        with open(CACHE, encoding="utf-8") as f:
            raw = json.load(f)
    raw = measure(raw)
    analyse(raw)


if __name__ == "__main__":
    main()
