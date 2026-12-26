# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box probe driver for specs/jdk-regex (Unicode tables).
# 1. Character.UnicodeBlock.of(cp) for every code point -> tables/blocks.tsv
#    (code points for which of() returns null are omitted).
# 2. Cross-check: regex /\p{In<CONSTANT>}+/ for every block seen must give the
#    same members.
# 3. Name spellings: candidates (block constants, Unicode Blocks.txt names and
#    PropertyValueAliases.txt blk aliases, used only as candidate lists; pass
#    their paths as argv[1] and argv[2]) are fed to UnicodeBlock.forName at
#    runtime; a sample is compiled as \p{In...} regex literals.
#    -> tables/block_names.tsv, probes/p30_blocks.txt
# No JDK or Elasticsearch source consulted.
import os, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from p30_lib import run, merge, write_tsv, jvm_info, PROBES
from p30_scripts import rle_of, regex_sets, forname, compile_check, pva, variants, pick_spellings

OF_SRC = r"""
int lo = params.lo; int hi = params.hi;
StringBuilder sb = new StringBuilder();
String prev = '';
for (int cp = lo; cp <= hi; cp++) {
  def b = Character.UnicodeBlock.of(cp);
  String t = b == null ? 'null' : b.toString();
  if (!t.equals(prev)) { sb.append(Integer.toHexString(cp)).append(':').append(t).append(';'); prev = t; }
}
return sb.toString();
"""
FORNAME_SRC = r"""
StringBuilder sb = new StringBuilder();
for (def n : params.names) {
  try { sb.append(Character.UnicodeBlock.forName(n).toString()); } catch (IllegalArgumentException e) { sb.append('-'); }
  sb.append(';');
}
return sb.toString();
"""


def main():
    jdk = jvm_info()
    log = []
    runs = rle_of(OF_SRC)
    n = write_tsv("blocks.tsv", "Character.UnicodeBlock.of(cp).toString() per code point, run-length "
                  "lo<TAB>hi<TAB>block; code points where of() is null are omitted; measured black-box on "
                  "ES 9.6.0 node via Painless; " + jdk, runs)
    log.append("blocks.tsv rows %d, covered cps %d" % (n, sum(b - a + 1 for a, b, _ in runs)))
    consts = sorted(set(r[2] for r in runs))
    log.append("distinct blocks returned by of(): %d" % len(consts))
    multi = [c for c in consts if sum(1 for r in runs if r[2] == c) > 1]
    log.append("blocks with more than one run: %s" % multi)
    # 2. regex cross-check
    lits = ["/\\p{In%s}+/" % v for v in consts]
    rs = regex_sets(lits)
    mism = 0
    for i, v in enumerate(consts):
        api = merge([(a, b) for a, b, t in runs if t == v])
        if api != rs[i]:
            mism += 1
            log.append("MISMATCH regex \\p{In%s}: regex %s api %s" % (v, rs[i][:5], api[:5]))
    log.append("regex \\p{In<CONSTANT>} vs UnicodeBlock.of: %d mismatches over %d blocks" % (mism, len(consts)))
    # 3. names
    uni = []
    for line in open(sys.argv[1], "rb").read().decode("utf-8").split("\n"):
        line = line.split("#")[0].strip()
        if ";" in line:
            uni.append(line.split(";")[1].strip())
    cands = set()
    extra = ["Surrogates Area", "Greek", "Cyrillic Supplementary", "Combining Marks for Symbols"]
    srcnames = set(consts + ["SURROGATES_AREA"] + uni + extra)
    for v in consts + ["SURROGATES_AREA"]:
        cands.update(variants(v))
    for u in uni + extra:
        cands.update(variants(u))
        srcnames.add(u.replace(" ", ""))
    for f in pva(sys.argv[2], "blk"):
        for a in f:
            cands.update(variants(a))
            srcnames.add(a)
    cands = sorted(cands)
    fn = forname(FORNAME_SRC, cands)
    acc = sorted((fn[c], c) for c in cands if fn[c] != "-")
    rej = [c for c in cands if fn[c] == "-"]
    log.append("forName candidates %d, accepted %d, rejected %d" % (len(cands), len(acc), len(rej)))
    log.append("accepted constants not returned by of(): %s" % sorted(set(a for a, _ in acc) - set(consts)))
    log.append("Blocks.txt names not accepted as written: %s" % [u for u in uni if fn.get(u) == "-"])
    acc_names = [c for _, c in acc]
    ci = forname(FORNAME_SRC, [c.lower() for c in acc_names] + [c.upper() for c in acc_names] +
                 [c.swapcase() for c in acc_names])
    bad = [c for c in acc_names if not (ci[c.lower()] == ci[c.upper()] == ci[c.swapcase()] == fn[c])]
    log.append("case variants agree with forName: %s (bad %s)" % (not bad, bad[:10]))
    rows = pick_spellings(acc, srcnames)
    write_tsv("block_names.tsv", "UnicodeBlock constant<TAB>accepted name spelling (case-insensitive: one row "
              "per case-folded spelling); measured with UnicodeBlock.forName on candidate names (constants, "
              "Blocks.txt names, PropertyValueAliases blk aliases, separator variants), regex \\p{In...} "
              "acceptance confirmed on a sample (see tables.md); " + jdk, rows)
    log.append("block_names.tsv rows %d" % len(rows))
    log.append("rejected: " + " | ".join(rej))
    sample = ["Greek", "GREEK", "Greek and Coptic", "GreekandCoptic", "Greek_and_Coptic", "GREEK_AND_COPTIC",
              "Greek-and-Coptic", "Basic Latin", "BasicLatin", "BASIC_LATIN", "Basic_Latin", "ASCII",
              "Latin-1 Supplement", "Latin-1Supplement", "Latin_1_Supplement", "LATIN_1_SUPPLEMENT",
              "Latin1Supplement", "Latin_1_Sup", "Latin_1", "Surrogates_Area", "SurrogatesArea",
              "High Surrogates", "HIGH_SURROGATES", "Cyrillic Supplementary", "CyrillicSupplementary",
              "Cyrillic_Supplementary", "Cyrillic Supplement", "CYRILLIC_SUPPLEMENT", "Cyrillic_Sup",
              "Combining Marks for Symbols", "CombiningMarksforSymbols", "Combining_Marks_For_Symbols",
              "Diacriticals_For_Symbols", "Emoticons", "Arabic Extended-A", "ArabicExtended-A",
              "ARABIC_EXTENDED_A", "Arabic_Extended_A", "CJK Unified Ideographs Extension J",
              "CJK_Ext_J", "Sidetic", "Tai Yo", "TaiYo", "TAI_YO", "Misc_Symbols", "Miscellaneous Symbols"]
    cc = compile_check("In", sample)
    extra = [s for s in sample if s not in fn]
    fx = forname(FORNAME_SRC, extra) if extra else {}
    for s in sample:
        log.append("regex \\p{In%s}: %s   forName: %s" % (s, cc.get(s, "?"), fn.get(s, fx.get(s))))
    txt = "\n".join(log) + "\n"
    with open(os.path.join(PROBES, "p30_blocks.txt"), "wb") as f:
        f.write(txt.encode("utf-8"))
    print(txt)


if __name__ == "__main__":
    main()
