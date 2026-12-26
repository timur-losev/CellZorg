# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box verification for specs/jdk-regex (Unicode tables).
# 1. Structural checks of every tables/*.tsv (sorted, non-overlapping, maximal
#    runs; gc and script tables cover 0..10FFFF exactly once).
# 2. Spot checks: for every table, sampled code points (seeded random, range
#    boundaries and their neighbours) are re-probed one code point per string
#    with fresh scripts, and compared with the table.
# Writes probes/p30_verify.txt.  No JDK or Elasticsearch source consulted.
import os, random, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from p30_lib import run, ranges_of, read_tsv, TABLES, PROBES, MAXCP
from p30_sets import SETS

LOG = []
rnd = random.Random(30)


def say(s):
    LOG.append(s)
    print(s)


def structural():
    for fn in sorted(os.listdir(TABLES)):
        rows = read_tsv(fn)
        if fn in ("to_upper.tsv", "to_lower.tsv"):
            cps = [int(r[0], 16) for r in rows]
            ok = cps == sorted(set(cps)) and all(int(r[0], 16) != int(r[1], 16) for r in rows)
            say("%-36s rows=%5d mapping: sorted/unique/non-identity %s" % (fn, len(rows), ok))
            continue
        if fn in ("script_names.tsv", "block_names.tsv", "gc_numbers.tsv"):
            say("%-36s rows=%5d (name list)" % (fn, len(rows)))
            continue
        rs = ranges_of(fn)
        ok = all(a <= b for a, b, *_ in rs)
        ok = ok and all(rs[i][1] < rs[i + 1][0] for i in range(len(rs) - 1))
        maximal = all(not (rs[i][1] + 1 == rs[i + 1][0] and rs[i][2:] == rs[i + 1][2:]) for i in range(len(rs) - 1))
        cover = sum(b - a + 1 for a, b, *_ in rs)
        full = rs[0][0] == 0 and rs[-1][1] == MAXCP and cover == MAXCP + 1
        say("%-36s rows=%5d sorted/non-overlapping %s maximal %s cps=%d%s" % (
            fn, len(rs), ok, maximal, cover, " covers 0..10FFFF exactly once" if full else ""))


def sample(rs, n_rand=30, n_runs=12):
    cps = set(rnd.randrange(0, MAXCP + 1) for _ in range(n_rand))
    cps |= set(rnd.randrange(0, 0x10000) for _ in range(n_rand // 2))
    for r in rnd.sample(rs, min(n_runs, len(rs))):
        a, b = r[0], r[1]
        cps |= {a, b, max(a - 1, 0), min(b + 1, MAXCP), rnd.randrange(a, b + 1)}
    cps |= {0xD800, 0xDBFF, 0xDC00, 0xDFFF, 0x10FFFF, 0}
    return sorted(cps)


def lookup(rs, cp):
    for r in rs:
        if r[0] <= cp <= r[1]:
            return r[2] if len(r) > 2 else True
    return None if rs and len(rs[0]) > 2 else False


SET_SRC = r"""
def P = [PATS];
Pattern p = P[params.i];
StringBuilder out = new StringBuilder();
for (def cp : params.cps) {
  String s = new StringBuilder().appendCodePoint(cp).toString();
  out.append(p.matcher(s).find() ? '1' : '0');
}
return out.toString();
""".replace("PATS", ", ".join(lit.replace("+/", "/") for _, lit, _ in SETS))


def verify_sets():
    total = bad = 0
    for i, (name, lit, desc) in enumerate(SETS):
        if name.startswith("gc:"):
            continue
        rs = ranges_of(name + ".tsv")
        cps = sample(rs)
        res = run(SET_SRC, {"i": i, "cps": cps})
        errs = [("%X" % c) for c, r in zip(cps, res) if (r == "1") != lookup(rs, c)]
        total += len(cps)
        bad += len(errs)
        say("spot %-34s %3d cps (%3d members) mismatches: %s" % (
            name, len(cps), res.count("1"), " ".join(errs) or "none"))
    return total, bad


GC_SRC = r"""
def P = ['Lu': /\p{Lu}/, 'Ll': /\p{Ll}/, 'Lt': /\p{Lt}/, 'Lm': /\p{Lm}/, 'Lo': /\p{Lo}/, 'Mn': /\p{Mn}/,
 'Mc': /\p{Mc}/, 'Me': /\p{Me}/, 'Nd': /\p{Nd}/, 'Nl': /\p{Nl}/, 'No': /\p{No}/, 'Pc': /\p{Pc}/, 'Pd': /\p{Pd}/,
 'Ps': /\p{Ps}/, 'Pe': /\p{Pe}/, 'Pi': /\p{Pi}/, 'Pf': /\p{Pf}/, 'Po': /\p{Po}/, 'Sm': /\p{Sm}/, 'Sc': /\p{Sc}/,
 'Sk': /\p{Sk}/, 'So': /\p{So}/, 'Zs': /\p{Zs}/, 'Zl': /\p{Zl}/, 'Zp': /\p{Zp}/, 'Cc': /\p{Cc}/, 'Cf': /\p{Cf}/,
 'Cs': /\p{Cs}/, 'Co': /\p{Co}/, 'Cn': /\p{Cn}/];
StringBuilder out = new StringBuilder();
for (def cp : params.cps) {
  String s = new StringBuilder().appendCodePoint(cp).toString();
  out.append(Character.getType((int)cp)).append(':');
  for (def e : P.entrySet()) { if (e.getValue().matcher(s).find()) { out.append(e.getKey()); } }
  out.append(';');
}
return out.toString();
"""


def verify_gc():
    nums = {int(r[0]): r[1] for r in read_tsv("gc_numbers.tsv")}
    rs = ranges_of("general_category.tsv")
    cps = sample(rs, 40, 20)
    res = run(GC_SRC, {"cps": cps}).split(";")[:-1]
    errs = []
    for c, r in zip(cps, res):
        t, regs = r.split(":")
        exp = lookup(rs, c)
        if nums[int(t)] != exp or regs != exp:
            errs.append("%X(table %s, getType %s, regex %s)" % (c, exp, t, regs))
    say("spot general_category.tsv %d cps mismatches: %s" % (len(cps), " ".join(errs) or "none"))
    return len(cps), len(errs)


SC_SRC = r"""
StringBuilder out = new StringBuilder();
for (def cp : params.cps) {
  out.append(Character.UnicodeScript.of((int)cp).name()).append(':');
  def b = Character.UnicodeBlock.of((int)cp);
  out.append(b == null ? 'null' : b.toString()).append(';');
}
return out.toString();
"""
SCRX_TMPL = r"""
def P = [PATS];
StringBuilder out = new StringBuilder();
for (int k = 0; k < params.cps.size(); k++) {
  String s = new StringBuilder().appendCodePoint(params.cps[k]).toString();
  out.append(P[k].matcher(s).find() ? '1' : '0');
}
return out.toString();
"""


def verify_scripts_blocks():
    sc = ranges_of("scripts.tsv")
    bl = ranges_of("blocks.tsv")
    cps = sorted(set(sample(sc, 30, 15)) | set(sample(bl, 0, 15)))
    res = run(SC_SRC, {"cps": cps}).split(";")[:-1]
    e1, e2 = [], []
    for c, r in zip(cps, res):
        s, b = r.split(":")
        if s != lookup(sc, c):
            e1.append("%X(%s vs %s)" % (c, s, lookup(sc, c)))
        if (None if b == "null" else b) != lookup(bl, c):
            e2.append("%X(%s vs %s)" % (c, b, lookup(bl, c)))
    say("spot scripts.tsv (UnicodeScript.of, fresh) %d cps mismatches: %s" % (len(cps), " ".join(e1) or "none"))
    say("spot blocks.tsv (UnicodeBlock.of, fresh) %d cps mismatches: %s" % (len(cps), " ".join(e2) or "none"))
    # regex route: \p{Is<script>} / \p{In<block>} with the table's value, one literal per sampled cp
    sel = cps[:60]
    lits = ["/\\p{Is%s}/" % lookup(sc, c) for c in sel]
    r1 = run(SCRX_TMPL.replace("PATS", ", ".join(lits)), {"cps": sel})
    selb = [c for c in cps if lookup(bl, c)][:60]
    litsb = ["/\\p{In%s}/" % lookup(bl, c) for c in selb]
    r2 = run(SCRX_TMPL.replace("PATS", ", ".join(litsb)), {"cps": selb})
    say("spot scripts.tsv via regex \\p{Is<script>}: %d cps, all match: %s" % (len(sel), r1 == "1" * len(sel)))
    say("spot blocks.tsv via regex \\p{In<block>}: %d cps, all match: %s" % (len(selb), r2 == "1" * len(selb)))
    return 2 * len(cps) + len(sel) + len(selb), len(e1) + len(e2) + r1.count("0") + r2.count("0")


CASE_SRC = r"""
StringBuilder out = new StringBuilder();
for (def c : params.cps) {
  int cp = c;
  String s = new StringBuilder().appendCodePoint(cp).toString();
  String su = s.toUpperCase(Locale.ROOT); String sl = s.toLowerCase(Locale.ROOT);
  int u = su.codePointCount(0, su.length()) == 1 ? su.codePointAt(0) : -1;
  int l = sl.codePointCount(0, sl.length()) == 1 ? sl.codePointAt(0) : -1;
  if (cp < 0x10000) { u = (int)Character.toUpperCase((char)cp); l = (int)Character.toLowerCase((char)cp); }
  out.append(Integer.toHexString(u)).append(':').append(Integer.toHexString(l)).append(';');
}
return out.toString();
"""
CASERX_TMPL = r"""
def P = [PATS];
StringBuilder out = new StringBuilder();
for (int k = 0; k < params.a.size(); k++) {
  String s = new StringBuilder().appendCodePoint(params.b[k]).toString();
  out.append(P[k].matcher(s).find() ? '1' : '0');
}
return out.toString();
"""


def verify_case():
    up = {int(a, 16): int(b, 16) for a, b in read_tsv("to_upper.tsv")}
    lo = {int(a, 16): int(b, 16) for a, b in read_tsv("to_lower.tsv")}
    cps = set(rnd.sample(sorted(up), 25)) | set(rnd.sample(sorted(lo), 25))
    cps |= set(rnd.sample([c for c in up if c >= 0x10000], 10)) | set(rnd.sample([c for c in lo if c >= 0x10000], 10))
    cps |= set(rnd.randrange(0, 0x20000) for _ in range(20))
    cps = sorted(cps)
    res = run(CASE_SRC, {"cps": cps}).split(";")[:-1]
    errs = []
    for c, r in zip(cps, res):
        u, l = (int(x, 16) for x in r.split(":"))
        if u != up.get(c, c) or l != lo.get(c, c):
            errs.append("%X" % c)
    say("spot to_upper/to_lower %d cps mismatches: %s" % (len(cps), " ".join(errs) or "none"))
    # regex /iu route for supplementary pairs: /\x{cp}/iu must match the mapped cp
    pairs = [(c, up[c]) for c in sorted(up) if c >= 0x10000]
    pairs = rnd.sample(pairs, 20) + rnd.sample([(c, lo[c]) for c in sorted(lo) if c >= 0x10000], 20)
    lits = ["/\\x{%X}/iu" % a for a, _ in pairs]
    r = run(CASERX_TMPL.replace("PATS", ", ".join(lits)), {"a": [a for a, _ in pairs], "b": [b for _, b in pairs]})
    say("spot supplementary mappings via /\\x{cp}/iu matching the mapped cp: %d pairs, all match: %s" % (
        len(pairs), r == "1" * len(pairs)))
    return len(cps) + len(pairs), len(errs) + r.count("0")


def main():
    structural()
    t = b = 0
    for f in (verify_sets, verify_gc, verify_scripts_blocks, verify_case):
        x, y = f()
        t += x
        b += y
    say("TOTAL spot checks %d, mismatches %d" % (t, b))
    with open(os.path.join(PROBES, "p30_verify.txt"), "wb") as f:
        f.write(("\n".join(LOG) + "\n").encode("utf-8"))


if __name__ == "__main__":
    main()
