# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box probes (specs/jdk-regex). No JDK source consulted.
# Measures the exact number of characters an operation reads through the
# regex limit wrapper.  Trick: the input is s + padding, the operation runs
# inside region(0, len(s)) so the padding is never read but raises the
# budget (factor 6 x total length).  The operation is repeated 6*j times on
# the same Matcher (the read counter is never reset); the smallest padding k
# that avoids the limit error gives reads-per-operation = (len(s) + k) / j.
import os, sys, json; sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from pl import execute, short, esc, OUT
SRC = r"""
boolean ok(def p, String s, String pad, int k, int op, int reps) {
  int n = s.length();
  def m = p.matcher(s + pad.substring(0, k));
  try {
    for (int r = 0; r < reps; ++r) {
      m.region(0, n);
      if (op == 0) { m.find(); }
      else if (op == 1) { while (m.find()) {} }
      else if (op == 2) { m.matches(); }
      else { m.lookingAt(); }
    }
    return true;
  } catch (Exception e) {
    if (e.toString().contains('too many characters')) { return false; }
    throw e;
  }
}
def p = PAT;
int lo = 0; int hi = params.pad.length();
if (!ok(p, params.s, params.pad, hi, params.op, params.reps)) { return -1; }
if (ok(p, params.s, params.pad, 0, params.op, params.reps)) { return 0; }
while (hi - lo > 1) { int mid = (lo + hi) / 2; if (ok(p, params.s, params.pad, mid, params.op, params.reps)) { hi = mid; } else { lo = mid; } }
return hi;
"""
OPS = {"find": 0, "findall": 1, "matches": 2, "lookingAt": 3}
PAD = "\u0000" * 30000

def u16(s):
    return len(s.encode("utf-16-le")) // 2


def reads(lit, s, op):
    j = 1
    while True:
        r = execute(SRC.replace("PAT", lit), {"s": s, "pad": PAD, "op": OPS[op], "reps": 6 * j})
        if "result" not in r:
            return "ERR " + short(r)
        k = int(r["result"])
        if k == -1:
            return ">%d" % ((u16(s) + len(PAD)) // j)
        if k == 0:
            if j >= 4096:
                return "0"
            j *= 8
            continue
        n = u16(s) + k
        return str(n // j) if n % j == 0 else "%.2f" % (n / j)

CASES2 = [
 ("/./", "\U0001F600\U0001F600", "findall"), ("/./", "\U0001F600", "matches"), ("/\\x{1F600}/", "ab\U0001F600", "find"),
 ("/a+/", "aaab", "find"), ("/a+b/", "aaab", "find"), ("/a+b/", "aaaa", "find"), ("/\\w+/", "abc def", "findall"), ("/\\s+/", "a  b", "findall"),
 ("/[a-z]+\\d/", "abcdef", "find"), ("/a*b/", "aaaa", "find"), ("/a*?b/", "aaaa", "find"), ("/(ab)+/", "ababab", "find"), ("/(?:ab)+c/", "ababab", "find"),
 ("/a{2,3}/", "aaaa", "findall"), ("/\\d{3}/", "12a456", "find"), ("/(\\w+)\\s(\\w+)/", "hello world", "find"), ("/^\\w+$/", "abc def", "find"),
 ("/\\b\\w+\\b/", "ab cd", "findall"), ("/[^,]+/", "a,b,c", "findall"), ("/,/", "a,b,c", "findall"), ("/(?i)abcd/", "x" * 40, "find"), ("/\\Qabcd\\E/", "x" * 40, "find"),
 ("/abcd/i", "x" * 40, "find"), ("/abcd/u", "x" * 40, "find"), ("/abcd/m", "x" * 40, "find"), ("/abcd|q/", "x" * 40, "find"), ("/abcd+/", "x" * 40, "find"), ("/(abcd)/", "x" * 40, "find"),
 ("/abc/", "x" * 40, "find"), ("/abcde/", "x" * 40, "find"), ("/\\u00e9bcd/", "x" * 40, "find"), ("/\\x{1F600}bcd/", "x" * 40, "find"), ("/abcd/", "x" * 40, "matches"), ("/abcd/", "x" * 40, "lookingAt"),
 ("/abcd/", "x" * 40, "findall"), ("/abcd/", "abcd" * 10, "findall"), ("/abcd/", "abcx" * 10, "find"), ("/a.*b/", "a" + "x" * 10, "find"), ("/a.*b/", "a" * 10, "find"),
 ("/(a*)*b/", "aaaa", "find"), ("/(a?){4}a{4}/", "aaaa", "find"), ("/(x+x+)+y/", "xxxxxxxx", "find"), ("/a(?!b)/", "abac", "findall"), ("/(?<!a)b/", "abcb", "findall"),
]
CASES = [
 ("/a/", "a", "find"), ("/a/", "ba", "find"), ("/a/", "bbbba", "find"), ("/a/", "bbbbbbbbba", "find"), ("/a/", "bbbb", "find"), ("/a/", "bbbbbbbb", "find"),
 ("/a/", "aaaa", "findall"), ("/a/", "abababab", "findall"), ("/a/", "a", "matches"), ("/a/", "ab", "matches"), ("/a/", "ab", "lookingAt"),
 ("/ab/", "xxxxxxab", "find"), ("/abc/", "xxxxxxabc", "find"), ("/abcd/", "xxxxxxxxxxxxxxxxxxxxabcd", "find"), ("/abcd/", "x" * 40, "find"), ("/abcdefgh/", "x" * 40, "find"), ("/abcdefgh/", "x" * 80, "find"),
 ("/abcdefgh/", "x" * 32 + "abcdefgh", "find"), ("/abcdefgh/", "abcdefgh", "matches"),
 ("/a+/", "aaaa", "find"), ("/a+/", "aaaaaaaa", "find"), ("/a*/", "aaaa", "matches"), ("/a*?/", "aaaa", "matches"), ("/a*+/", "aaaa", "matches"), ("/.*/", "abcdefgh", "matches"), ("/.*/", "abcdefgh", "find"),
 ("/.*x/", "abcdefgh", "find"), ("/.*x/", "abcd", "find"), ("/.*?x/", "abcd", "find"), ("/(a+)+b/", "aaaa", "find"), ("/(a+)+b/", "aaaaaaaa", "find"), ("/(a|b)*c/", "abab", "find"), ("/(?:a|b)*c/", "abab", "find"),
 ("/x*/", "abcd", "findall"), ("/\\b/", "ab cd", "findall"), ("/^a/", "bbbb", "find"), ("/a$/", "bbbb", "find"), ("/(?i)a/", "bbba", "find"), ("/[ab]/", "cccca", "find"), ("/\\d+/", "abc123", "find"),
 ("/./", "\U0001F600\U0001F600", "findall"), ("/(?<=a)b/", "aab", "find"), ("/a(?=b)/", "aab", "find"), ("/(a)\\1/", "xaa", "find"), ("/a|b|c/", "xxc", "find"), ("/cat|dog/", "xxdog", "find"),
 ("/\\w+@\\w+/", "hello world foo@bar", "find"), ("/(\\d{3})-(\\d{4})/", "call 555-1234 now", "find"),
]
out = []
for lit, s, op in (CASES2 if "2" in sys.argv[1:] else CASES):
    r = reads(lit, s, op)
    line = "%-16s %-28s %-9s n=%-3d reads=%s" % (lit, esc(s, True), op, u16(s), r)
    print(line); out.append(line)
with open(os.path.join(OUT, "p20_reads%s.txt" % ("b" if "2" in sys.argv[1:] else "")), "w", encoding="utf-8", newline="\n") as f:
    f.write("\n".join(out) + "\n")
