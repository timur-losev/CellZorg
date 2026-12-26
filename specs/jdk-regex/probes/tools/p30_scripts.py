# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box probe driver for specs/jdk-regex (Unicode tables).
# 1. Character.UnicodeScript.of(cp) for every code point -> tables/scripts.tsv
# 2. Cross-check: regex /\p{Is<NAME>}+/ for every UnicodeScript constant must
#    give the same members (find-all per chunk, lone surrogates one by one).
# 3. Name spellings: candidate names (from the constants, and from Unicode's
#    PropertyValueAliases.txt, used only as a candidate list; pass its path as
#    argv[1]) are fed to UnicodeScript.forName at runtime; a sample is also
#    compiled as \p{Is...} regex literals to confirm the regex accepts the same
#    names.  -> tables/script_names.tsv, probes/p30_scripts.txt
# No JDK or Elasticsearch source consulted.
import os, sys, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from p30_lib import chunks, run, merge, split_gap, write_tsv, jvm_info, TABLES, PROBES
from pl import execute, short

OF_SRC = r"""
int lo = params.lo; int hi = params.hi;
StringBuilder sb = new StringBuilder();
String prev = '';
for (int cp = lo; cp <= hi; cp++) {
  String t = Character.UnicodeScript.of(cp).name();
  if (!t.equals(prev)) { sb.append(Integer.toHexString(cp)).append(':').append(t).append(';'); prev = t; }
}
return sb.toString();
"""
VALUES_SRC = r"""
StringBuilder sb = new StringBuilder();
for (def v : Character.UnicodeScript.values()) { sb.append(v.name()).append(';'); }
return sb.toString();
"""
FORNAME_SRC = r"""
StringBuilder sb = new StringBuilder();
for (def n : params.names) {
  try { sb.append(Character.UnicodeScript.forName(n).name()); } catch (IllegalArgumentException e) { sb.append('-'); }
  sb.append(';');
}
return sb.toString();
"""
REGEX_TMPL = r"""
def P = [PATS];
int lo = params.lo; int hi = params.hi;
StringBuilder b = new StringBuilder();
for (int cp = lo; cp <= hi; cp++) { if (cp < 0xD800 || cp > 0xDFFF) { b.appendCodePoint(cp); } }
String s = b.toString();
StringBuilder out = new StringBuilder();
for (def i : params.idx) {
  Pattern p = P[i];
  out.append(i).append('=');
  def m = p.matcher(s);
  while (m.find()) {
    out.append(Integer.toHexString(s.codePointAt(m.start()))).append('-').append(Integer.toHexString(s.codePointBefore(m.end()))).append(',');
  }
  if (lo <= 0xD800 && hi >= 0xDFFF) {
    for (int cp = 0xD800; cp <= 0xDFFF; cp++) {
      if (p.matcher(new StringBuilder().append((char)cp).toString()).find()) { out.append('s').append(Integer.toHexString(cp)).append(','); }
    }
  }
  out.append(';');
}
return out.toString();
"""


def regex_sets(lits, group=40):
    src = REGEX_TMPL.replace("PATS", ", ".join(lits))
    got = {i: [] for i in range(len(lits))}
    for lo, hi in chunks():
        for g0 in range(0, len(lits), group):
            idx = list(range(g0, min(g0 + group, len(lits))))
            res = run(src, {"lo": lo, "hi": hi, "idx": idx})
            for part in res.split(";"):
                if not part:
                    continue
                i, body = part.split("=")
                for r in body.split(","):
                    if not r:
                        continue
                    if r.startswith("s"):
                        c = int(r[1:], 16)
                        got[int(i)].append((c, c))
                    else:
                        a, b = (int(x, 16) for x in r.split("-"))
                        got[int(i)].extend(split_gap(a, b))
    return {i: merge(v) for i, v in got.items()}


def rle_of(src):
    runs = []
    for lo, hi in chunks():
        res = run(src, {"lo": lo, "hi": hi})
        pts = [x.split(":") for x in res.split(";") if x]
        for i, (c, t) in enumerate(pts):
            a = int(c, 16)
            b = int(pts[i + 1][0], 16) - 1 if i + 1 < len(pts) else hi
            if t != "null":
                runs.append((a, b, t))
    return merge(runs)


def forname(src, names, group=400):
    out = {}
    for g0 in range(0, len(names), group):
        part = names[g0:g0 + group]
        res = run(src, {"names": part}).split(";")[:-1]
        assert len(res) == len(part)
        out.update(zip(part, res))
    return out


def compile_check(prefix, names):
    """Compile \\p{<prefix><name>} as a regex literal, one script each.
    Returns name -> 'OK' or the innermost error reason."""
    out = {}
    for n in names:
        lit = "/\\p{%s%s}/" % (prefix, n)
        resp = execute("def p = %s; return p.pattern();" % lit)
        if "result" in resp:
            out[n] = "OK"
        else:
            s = short(resp)
            if "compilations" in s:
                time.sleep(60)
                return out
            out[n] = s.split(" || ")[-1].replace("\r", "\\r").replace("\n", "\\n")
        time.sleep(0.05)
    return out


def pva(path, key):
    rows = []
    for line in open(path, "rb").read().decode("utf-8").split("\n"):
        line = line.split("#")[0].strip()
        if not line:
            continue
        f = [x.strip() for x in line.split(";")]
        if f[0] == key:
            rows.append(f[1:])
    return rows


def variants(n):
    vs = {n, n.replace("_", " "), n.replace("_", ""), n.replace("_", "-"), n.replace(" ", ""),
          n.replace(" ", "_"), n.replace("-", "_"), n.replace("-", ""), n.replace("-", " "),
          n.replace(" ", "").replace("-", "").replace("_", ""), n.upper(), n.lower()}
    return sorted(v for v in vs if v)


def pick_spellings(acc, srcnames):
    """acc: (constant, accepted spelling).  Names are case-insensitive, so keep
    one row per case-folded spelling, preferring the casing found in the
    source lists (constants, Unicode files) over generated variants."""
    best = {}
    for cst, c in acc:
        k = (cst, c.upper())
        cur = best.get(k)
        if cur is None or (c in srcnames and cur not in srcnames):
            best[k] = c
    return sorted((cst, c) for (cst, _), c in best.items())


def main():
    jdk = jvm_info()
    log = []
    runs = rle_of(OF_SRC)
    n = write_tsv("scripts.tsv", "Character.UnicodeScript.of(cp).name() per code point, run-length "
                  "lo<TAB>hi<TAB>script; measured black-box on ES 9.6.0 node via Painless; " + jdk, runs)
    log.append("scripts.tsv rows %d" % n)
    values = [x for x in run(VALUES_SRC, {}).split(";") if x]
    log.append("UnicodeScript.values(): %d constants" % len(values))
    used = sorted(set(r[2] for r in runs))
    log.append("constants never returned by of(): %s" % [v for v in values if v not in used])
    # 2. regex cross-check
    lits = ["/\\p{Is%s}+/" % v for v in values]
    rs = regex_sets(lits)
    mism = 0
    for i, v in enumerate(values):
        api = merge([(a, b) for a, b, t in runs if t == v])
        if api != rs[i]:
            mism += 1
            log.append("MISMATCH regex \\p{Is%s} vs of(): regex %d runs, api %d runs" % (v, len(rs[i]), len(api)))
    log.append("regex \\p{Is<CONSTANT>} vs UnicodeScript.of: %d mismatches over %d scripts" % (mism, len(values)))
    # 3. names
    cands = set()
    srcnames = set(values)
    for v in values:
        cands.update(variants(v))
        cands.update(variants(v.title()))
    for f in pva(sys.argv[1], "sc"):
        for a in f:
            cands.update(variants(a))
            srcnames.add(a)
    cands = sorted(cands)
    fn = forname(FORNAME_SRC, cands)
    acc = sorted((fn[c], c) for c in cands if fn[c] != "-")
    rej = [c for c in cands if fn[c] == "-"]
    log.append("forName candidates %d, accepted %d, rejected %d" % (len(cands), len(acc), len(rej)))
    log.append("rejected: " + " | ".join(rej))
    # case-insensitivity check: forName of lower/upper of every accepted spelling
    acc_names = [c for _, c in acc]
    ci = forname(FORNAME_SRC, [c.lower() for c in acc_names] + [c.upper() for c in acc_names] +
                 [c.swapcase() for c in acc_names])
    bad = [c for c in acc_names if not (ci[c.lower()] == ci[c.upper()] == ci[c.swapcase()] == fn[c])]
    log.append("case variants agree with forName: %s (bad %s)" % (not bad, bad[:10]))
    # Collapse spellings to case-folded unique forms per constant
    rows = pick_spellings(acc, srcnames)
    write_tsv("script_names.tsv", "UnicodeScript constant<TAB>accepted name spelling (case-insensitive: one row "
              "per case-folded spelling); measured with UnicodeScript.forName on candidate names (constants, "
              "PropertyValueAliases sc aliases, separator variants), regex \\p{Is...} acceptance confirmed on a "
              "sample (see tables.md); " + jdk, rows)
    log.append("script_names.tsv rows %d" % len(rows))
    # sample of regex compile checks
    sample = ["Latin", "LATIN", "latn", "Old_Italic", "OldItalic", "Old Italic", "Old-Italic", "OLD_ITALIC",
              "Ital", "Qaac", "Copt", "Coptic", "Qaai", "Zinh", "Zyyy", "Zzzz", "Unknown", "Hrkt",
              "Katakana_Or_Hiragana", "KatakanaOrHiragana", "Nko", "Nkoo", "Phags_Pa", "PhagsPa", "Phag",
              "Hira", "Sgnw", "SignWriting", "Sign_Writing", "Hang", "Hangul", "Zmth", "Zsym", "Zxxx", "Latf",
              "Jpan", "Hanb", "Kore", "Brai", "Braille", "Common", "Inherited", "Garay", "Gara", "Toto",
              "Beria_Erfe", "Berf", "Tai_Yo", "Tayo", "Sidetic", "Sidt"]
    cc = compile_check("Is", sample)
    for s in sample:
        api = fn.get(s)
        if api is None:
            api = forname(FORNAME_SRC, [s])[s]
        log.append("regex \\p{Is%s}: %s   forName: %s" % (s, cc.get(s, "?"), api))
    txt = "\n".join(log) + "\n"
    with open(os.path.join(PROBES, "p30_scripts.txt"), "wb") as f:
        f.write(txt.encode("utf-8"))
    print(txt)


if __name__ == "__main__":
    main()
