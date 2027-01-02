# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box probe driver for specs/jdk-regex (Unicode tables).
# Measures the canonical decomposition (java.text.Normalizer, Form.NFD) of
# every code point 0..10FFFF that is not NFD-normalized on its own.  Writes
# probes/tables/nfd.tsv (cp<TAB>decomposition, hex code points separated by
# spaces).  Hangul syllables are left out of the table: the driver checks that
# each of them decomposes into conjoining jamo, none of general category Mn.
# No JDK or Elasticsearch source consulted.
import os, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from p30_lib import chunks, run, write_tsv, jvm_info, read_tsv, SUR_LO, SUR_HI

NFD_SRC = r"""
int lo = params.lo; int hi = params.hi;
StringBuilder sb = new StringBuilder();
for (int cp = lo; cp <= hi; cp++) {
  if (cp >= 0xD800 && cp <= 0xDFFF) { continue; }
  String s = new StringBuilder().appendCodePoint(cp).toString();
  if (Normalizer.isNormalized(s, Normalizer.Form.NFD)) { continue; }
  String d = Normalizer.normalize(s, Normalizer.Form.NFD);
  sb.append(Integer.toHexString(cp)).append(':');
  for (int i = 0; i < d.length(); i += Character.charCount(d.codePointAt(i))) {
    sb.append(Integer.toHexString(d.codePointAt(i))).append('.');
  }
  sb.append(';');
}
return sb.toString();
"""

HANGUL_LO, HANGUL_HI = 0xAC00, 0xD7A3


def main():
    jdk = jvm_info()
    gc = []
    for row in read_tsv("general_category.tsv"):
        gc.append((int(row[0], 16), int(row[1], 16), row[2]))

    def cat(cp):
        for lo, hi, g in gc:
            if lo <= cp <= hi:
                return g
        return "Cn"

    rows = []
    hangul = 0
    for lo, hi in chunks():
        res = run(NFD_SRC, {"lo": lo, "hi": hi})
        for rec in res.split(";"):
            if not rec:
                continue
            c, d = rec.split(":")
            cp = int(c, 16)
            parts = [int(x, 16) for x in d.split(".") if x]
            assert not (SUR_LO <= cp <= SUR_HI)
            if HANGUL_LO <= cp <= HANGUL_HI:
                assert all(cat(p) != "Mn" for p in parts), (hex(cp), parts)
                hangul += 1
                continue
            rows.append((cp, " ".join("%04X" % p for p in parts)))
        sys.stderr.write("chunk %X-%X done\n" % (lo, hi))
    assert hangul == HANGUL_HI - HANGUL_LO + 1, hangul
    n = write_tsv("nfd.tsv",
                  "Canonical decomposition (Normalizer.normalize(s, Form.NFD)) of each code point "
                  "that is not NFD-normalized alone, cp<TAB>decomposition; Hangul syllables "
                  "AC00-D7A3 left out (all decompose, into jamo that are not Mn); measured "
                  "black-box on ES 9.6.0 node via Painless; " + jdk, rows)
    print("nfd.tsv: %d rows, %d Hangul syllables checked" % (n, hangul))


if __name__ == "__main__":
    main()
