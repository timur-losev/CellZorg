# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box probes (specs/jdk-regex). No JDK source consulted.
import os, sys; sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from pl import run_cases, table
def T(body):
    return "try { " + body + " } catch (Exception e) { return 'EXC ' + e.toString(); }"
cases = [
 ("hitEnd/requireEnd", "def out = []; def ps = [/abc/, /abc/, /abc/, /a+/, /a+/, /a$/, /a$/, /a\\b/, /a(?=b)/, /a|ab/, /x/, /a*/, /a\\z/, /a\\Z/, /a$/m, /a{2}/, /a/, /a+?/, /\\w+$/, /a(?!b)/, /(?<=a)b/]; for (int i = 0; i < ps.size(); ++i) { def m = ps[i].matcher(params.s[i]); boolean f = m.find(); out.add(i + ':' + f + '/' + m.hitEnd() + '/' + m.requireEnd()); } return out;",
  {"s": ["ab", "abc", "xabcx", "aa", "aab", "a", "a\n", "a", "a", "a", "", "b", "a", "a", "a", "a", "ba", "aa", "ab", "a", "ab"]}),
 ("split limit trailing", "def r = []; for (int n = -1; n <= 5; n++) { def l = /,/.split('a,b,,', n); r.add(Arrays.asList(l)); } return r;"),
 ("concat bug min 1", T("return 'x' + /a/.pattern();")),
 ("concat bug min 2", T("def p = /a/; return 'x' + p.pattern();")),
 ("concat bug min 3", T("String s = /a/.pattern(); return 'x' + s;")),
 ("flags more", "return [/(?i)a(?-i)b/.flags(), /(?i)a|(?m)b/.flags(), /(?i)/.flags(), /a/l.flags(), /(?s)a/i.flags(), /(?-i)/i.flags()];"),
 ("pattern of literal", "return [/a\\/b/.pattern(), /\\\\/.pattern(), /a b/x.pattern()];"),
 ("matcher reuse after limit", T("def m = /a/.matcher(params.s); int n = 0; while (m.find()) { n++; } m.reset(); while (m.find()) { n++; } m.reset(); while (m.find()) { n++; } return n;"), {"s": "aaaa"}),
]
run_cases("p13_api3", cases)
table("p13_canon", [("/a\\u030A/c", "\u00e5"), ("/\u00e5/c", "a\u030a"), ("/[\u00e5]/c", "a\u030a"), ("/(?c)a\\u030A/", "\u00e5"), ("/a\\u030A/", "\u00e5"), ("/\u00e5/", "a\u030a"),
  ("/e\\u0301/c", "\u00e9 e\u0301"), ("/\u00e9/c", "e\u0301 \u00e9"), ("/\u00e9/ci", "E\u0301 \u00c9"), ("/a\\u0323\\u0307/c", "a\u0307\u0323"), ("/\u1e0b\u0323/c", "\u1e0d\u0307"),
  ("/./c", "e\u0301"), ("/\\u212b/c", "\u00c5 A\u030a"), ("/\uac01/c", "\u1100\u1161\u11a8"), ("/\u1100\u1161/c", "\uac00"), ("/\u00e9+/c", "e\u0301\u00e9e\u0301")])
