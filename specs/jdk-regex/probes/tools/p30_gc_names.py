# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box analysis for specs/jdk-regex (Unicode tables).
# Joins the raw Character.getType numbers (general_category_num.tsv, from
# p30_gc_case.py) with the regex classes \p{Lu}, \p{Ll}, ... measured by
# p30_sets.py (p30_gc_regex.json): each getType number must equal exactly one
# two-letter class.  Writes general_category.tsv (names) and gc_numbers.tsv,
# and checks the one-letter and LC/LD classes against unions.
import json, os, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from p30_lib import ranges_of, write_tsv, merge, jvm_info, TABLES, MAXCP


def to_set(runs):
    s = set()
    for r in runs:
        s.update(range(r[0], r[1] + 1))
    return s


def main():
    jdk = jvm_info()
    num = ranges_of("general_category_num.tsv")
    # coverage check
    nxt = 0
    for lo, hi, _ in num:
        assert lo == nxt, (lo, nxt)
        nxt = hi + 1
    assert nxt == MAXCP + 1
    gcj = json.load(open(os.path.join(TABLES, "..", "p30_gc_regex.json"), "rb"))
    gsets = {k: to_set(v) for k, v in gcj.items()}
    bynum = {}
    for lo, hi, t in num:
        bynum.setdefault(int(t), set()).update(range(lo, hi + 1))
    names = {}
    report = []
    for t, cps in sorted(bynum.items()):
        hits = [k for k, v in gsets.items() if len(k) == 2 and k not in ("LC", "LD") and v == cps]
        assert len(hits) == 1, (t, hits)
        names[t] = hits[0]
        report.append("getType %2d == \\p{%s} (%d cps)" % (t, hits[0], len(cps)))
    # every two-letter class used exactly once
    two = [k for k in gsets if len(k) == 2 and k not in ("LC", "LD")]
    unused = [k for k in two if k not in names.values()]
    for k in unused:
        report.append("\\p{%s} matches %d cps and equals no getType value" % (k, len(gsets[k])))
    # unions
    for big in "LMNPSZC":
        u = set().union(*[gsets[k] for k in two if k[0] == big])
        report.append("\\p{%s} == union of %s*: %s" % (big, big, gsets[big] == u))
    report.append("\\p{LC} == Lu|Ll|Lt: %s" % (gsets["LC"] == gsets["Lu"] | gsets["Ll"] | gsets["Lt"]))
    report.append("\\p{LD} == L|Nd: %s" % (gsets["LD"] == gsets["L"] | gsets["Nd"]))
    rows = merge([(lo, hi, names[int(t)]) for lo, hi, t in num])
    n = write_tsv("general_category.tsv",
                  "General category per code point, run-length lo<TAB>hi<TAB>gc; Character.getType(int) "
                  "measured for every code point, number->name by equality with the regex classes \\p{Lu}... "
                  "(see gc_numbers.tsv); measured black-box on ES 9.6.0 node via Painless; " + jdk, rows)
    write_tsv("gc_numbers.tsv", "Character.getType(int) value<TAB>general category name (regex class with the "
              "same members); measured black-box; " + jdk,
              [(str(t), names[t]) for t in sorted(names)])
    os.remove(os.path.join(TABLES, "general_category_num.tsv"))
    print("\n".join(report))
    print("general_category.tsv rows", n)


if __name__ == "__main__":
    main()
