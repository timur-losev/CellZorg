# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box probe driver for specs/jdk-regex (Unicode tables).
# Measures Character.getType(int) (run-length) and the simple case mappings
# for every code point 0..10FFFF.  Writes probes/tables/general_category_num.tsv
# (raw getType numbers), to_upper.tsv, to_lower.tsv and case_route_diff.txt.
# No JDK or Elasticsearch source consulted.
import os, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from p30_lib import chunks, run, merge, write_tsv, jvm_info, TABLES

GC_SRC = r"""
int lo = params.lo; int hi = params.hi;
StringBuilder sb = new StringBuilder();
int prev = -1;
for (int cp = lo; cp <= hi; cp++) {
  int t = Character.getType(cp);
  if (t != prev) { sb.append(Integer.toHexString(cp)).append(':').append(t).append(';'); prev = t; }
}
return sb.toString();
"""

# Painless exposes only the char overloads of Character.toUpperCase/
# toLowerCase (an int argument does not compile).  BMP code points use those;
# every code point is also mapped through String.toUpperCase/toLowerCase
# (Locale.ROOT) of a one-code-point string, which gives the full mapping.
CASE_SRC = r"""
int lo = params.lo; int hi = params.hi;
StringBuilder sb = new StringBuilder();
for (int cp = lo; cp <= hi; cp++) {
  int u = cp; int l = cp;
  if (cp < 0x10000) { u = (int)Character.toUpperCase((char)cp); l = (int)Character.toLowerCase((char)cp); }
  String s = new StringBuilder().appendCodePoint(cp).toString();
  String su = s.toUpperCase(Locale.ROOT); String sl = s.toLowerCase(Locale.ROOT);
  if (u != cp || l != cp || !su.equals(s) || !sl.equals(s)) {
    sb.append(Integer.toHexString(cp)).append(':').append(Integer.toHexString(u)).append(':').append(Integer.toHexString(l)).append(':');
    for (int i = 0; i < su.length(); i += Character.charCount(su.codePointAt(i))) { sb.append(Integer.toHexString(su.codePointAt(i))).append('.'); }
    sb.append(':');
    for (int i = 0; i < sl.length(); i += Character.charCount(sl.codePointAt(i))) { sb.append(Integer.toHexString(sl.codePointAt(i))).append('.'); }
    sb.append(';');
  }
}
return sb.toString();
"""


def main():
    jdk = jvm_info()
    gc_runs = []
    case = {}
    for lo, hi in chunks():
        res = run(GC_SRC, {"lo": lo, "hi": hi})
        pts = [x.split(":") for x in res.split(";") if x]
        for i, (c, t) in enumerate(pts):
            a = int(c, 16)
            b = int(pts[i + 1][0], 16) - 1 if i + 1 < len(pts) else hi
            gc_runs.append((a, b, int(t)))
        res = run(CASE_SRC, {"lo": lo, "hi": hi})
        for rec in res.split(";"):
            if not rec:
                continue
            c, u, l, su, sl = rec.split(":")
            case[int(c, 16)] = (int(u, 16), int(l, 16),
                                [int(x, 16) for x in su.split(".") if x],
                                [int(x, 16) for x in sl.split(".") if x])
        sys.stderr.write("chunk %X-%X done\n" % (lo, hi))
    gc_runs = merge(gc_runs)
    write_tsv("general_category_num.tsv",
              "Character.getType(int) raw numbers, run-length lo<TAB>hi<TAB>type; "
              "measured black-box on ES 9.6.0 node via Painless; " + jdk, gc_runs)
    # Case mappings.  BMP: Character.toUpperCase/toLowerCase(char).
    # Supplementary: the String route, accepted only when it yields exactly
    # one code point (otherwise recorded in case_route_diff.txt).
    up, low, diff = [], [], []
    for cp in sorted(case):
        u, l, su, sl = case[cp]
        if cp >= 0x10000:
            u = su[0] if len(su) == 1 else cp
            l = sl[0] if len(sl) == 1 else cp
            if len(su) != 1 or len(sl) != 1:
                diff.append("%X supplementary multi-cp String mapping up=%s low=%s" % (
                    cp, ".".join("%X" % x for x in su), ".".join("%X" % x for x in sl)))
        else:
            if [u] != su:
                diff.append("%X upper char=%X string=%s" % (cp, u, ".".join("%X" % x for x in su)))
            if [l] != sl:
                diff.append("%X lower char=%X string=%s" % (cp, l, ".".join("%X" % x for x in sl)))
        if u != cp:
            up.append((cp, u))
        if l != cp:
            low.append((cp, l))
    src = ("BMP: Character.toUpperCase(char); supplementary: String.toUpperCase(Locale.ROOT) of the "
           "one-code-point string (Painless exposes only the char overload)")
    write_tsv("to_upper.tsv", "Simple uppercase mapping cp<TAB>mapped, only cp != mapped; " + src +
              "; measured black-box on ES 9.6.0 node via Painless; " + jdk, up)
    write_tsv("to_lower.tsv", "Simple lowercase mapping cp<TAB>mapped, only cp != mapped; " +
              src.replace("Upper", "Lower") + "; measured black-box on ES 9.6.0 node via Painless; " + jdk, low)
    with open(os.path.join(os.path.dirname(TABLES), "tools", "..", "p30_case_routes.txt"), "wb") as f:
        f.write(("# Code points where Character.toXxxCase(char) and String.toXxxCase(Locale.ROOT) differ\n"
                 "# (BMP), or where the String route gives several code points (supplementary).\n"
                 + "\n".join(diff) + "\n").encode("utf-8"))
    print("gc runs", len(gc_runs), "upper", len(up), "lower", len(low), "diffs", len(diff))


if __name__ == "__main__":
    main()
