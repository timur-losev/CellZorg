# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box probes (specs/jdk-regex). No JDK source consulted.
import os, sys; sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from pl import run_cases
def T(body):
    return "try { " + body + " } catch (Exception e) { return 'EXC ' + e.toString(); }"
def R(pat, s, rep, first=False):
    meth = "replaceFirst" if first else "replaceAll"
    return ("%s %s on %r with %r" % (meth, pat, s, rep), T("return %s.matcher(params.s).%s(params.r);" % (pat, meth)), {"s": s, "r": rep})
cases = [
 ("lookingAt/matches", "def m = /a+/.matcher('aab'); def r = [m.lookingAt(), m.end()]; r.add(m.matches()); r.add(m.find()); return r;"),
 ("hitEnd/requireEnd", "def out = []; def ps = [/abc/, /abc/, /abc/, /a+/, /a+/, /a$/, /a$/, /a\\b/, /a(?=b)/, /a|ab/, /x/, /a*/, /a\\z/, /a\\Z/, /a$/m, /a{2}/, /a/]; for (int i = 0; i < ps.size(); ++i) { def m = ps[i].matcher(params.s[i]); boolean f = m.find(); out.add(ps[i].pattern() + ' on ' + params.s[i].replace('\\n', 'NL') + ' -> ' + f + '/' + m.hitEnd() + '/' + m.requireEnd()); } return out;",
  {"s": ["ab", "abc", "xabcx", "aa", "aab", "a", "a\n", "a", "a", "a", "", "b", "a", "a", "a", "a", "ba"]}),
 ("flags inline", "return [/(?i)a/.flags(), /a(?i)b/.flags(), /(?i)(?m)a/.flags(), /(?i:a)/.flags(), /(?-i)a/i.flags(), /(?x) (?i)a/.flags(), /(?d)a/.flags(), /(?U)a/.flags(), /(?u)a/.flags(), /(?c)a/.flags(), /((?i)a)/.flags()];"),
 R("/a/", "banana", "<$0>"), R("/(a)(n)?/", "banana", "[$1|$2]"), R("/(?<x>an)/", "banana", "${x}!"), R("/a/", "banana", "\\$"), R("/a/", "banana", "\\\\"),
 R("/a/", "banana", "\\q"), R("/a/", "banana", "$"), R("/a/", "banana", "x\\"), R("/a/", "banana", "$2"), R("/(a)/", "banana", "$2"), R("/(a)/", "banana", "$12"),
 R("/(a)/", "banana", "$1 2"), R("/(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)(k)/", "abcdefghijk", "$11-$10-$1"), R("/(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)/", "abcdefghij", "$11|$100|$10"),
 R("/(a)/", "banana", "${nope}"), R("/(?<x>a)/", "banana", "${x"), R("/(?<x>a)/", "banana", "${}"), R("/(?<x>a)/", "banana", "${1}"), R("/(?<x>a)/", "banana", "$x"),
 R("/(?<x>a)/", "banana", "${x_y}"), R("/(?<x>a)/", "banana", "${1x}"), R("/a/", "banana", "$a"), R("/a/", "banana", "$-1"), R("/(a)(b)?/", "a", "[$2]"), R("/x*/", "abc", "-"),
 R("/a*/", "baaac", "-"), R("/b/", "abc", "$0$0", True), R("/z/", "abc", "$9", False), R("/z/", "abc", "${q}"), R("/a/", "aaa", "\\${x}"), R("/a/", "", "x"), R("//", "ab", "-") if False else R("/(?:)/", "ab", "-"),
 R("/\\b/", "ab cd", "|"), R("/" + "\U0001F600" + "?/", "a\U0001F600b", "-"),
 ("replace state after", T("def m = /a/.matcher('banana'); m.find(); def r = m.replaceAll('x'); return [r, m.find()];")),
 ("replace after usePattern/region", T("def m = /a/.matcher('banana'); m.region(2,4); return [m.replaceAll('x'), m.replaceFirst('y')];")),
 ("replace group after", T("def m = /(a)/.matcher('banana'); m.replaceFirst('x'); return m.group(1);")),
 ("split basic", "def r = []; for (def l : [/:/.split('boo:and:foo'), /o/.split('boo:and:foo'), /o/.split('boo:and:foo', 5), /o/.split('boo:and:foo', -2), /o/.split('boo:and:foo', 0), /:/.split('boo:and:foo', 2), /:/.split('boo:and:foo', 1)]) { r.add(Arrays.asList(l)); } return r;"),
 ("split edge", "def r = []; for (def l : [/,/.split(''), /,/.split(','), /,/.split(',', -1), /,/.split(',a,,b,,'), /,/.split(',a,,b,,', -1), /x*/.split('abc'), /x*/.split('abc', -1), /(?=b)/.split('abab'), /b?/.split('abc'), /\\b/.split('ab cd'), /,/.split('a', -1), /a/.split('a'), /a/.split('aa'), /a/.split('aa',-1), /(?:)/.split(''), /(?:)/.split('', -1), /^/.split('ab'), /a/.split('ba'), /,/.split(',,'), /,/.split(',,',2)]) { r.add(Arrays.asList(l).toString() + '#' + l.length); } return r;"),
 ("split surrogates/zero-width", "def r = []; for (def l : [/(?:)/.split(params.s), /x?/.split(params.s, -1)]) { r.add(l.length); for (def x : l) { r.add(x.length()); } } return r;", {"s": "\U0001F600a"}),
 ("split limit trailing", "def r = []; for (int n = -1; n <= 5; n++) { r.add(n + '=' + Arrays.asList(/,/.split('a,b,,', n))); } return r;"),
 ("splitAsStream", "def r = []; r.add(/,/.splitAsStream('a,b,,').collect(Collectors.toList())); r.add(/,/.splitAsStream(',a').collect(Collectors.toList())); r.add(/x*/.splitAsStream('abc').collect(Collectors.toList())); r.add(/,/.splitAsStream('').collect(Collectors.toList())); r.add(/,/.splitAsStream(',').collect(Collectors.toList())); r.add(/(?=b)/.splitAsStream('bab').collect(Collectors.toList())); r.add(/b/.splitAsStream('bab').collect(Collectors.toList())); return r;"),
 ("String.replaceAll fn", T("return 'banana'.replaceAll(/a(n)?/, m -> m.group(1) == null ? '<' + m.group() + '>' : m.group(1).toUpperCase());")),
 ("String.replaceAll fn $", T("return 'banana'.replaceAll(/a/, m -> '$1\\\\');")),
 ("String.replaceAll fn no match", T("return 'banana'.replaceAll(/z/, m -> 'x');")),
 ("String.replaceAll fn null", T("return 'banana'.replaceAll(/a/, m -> null);")),
 ("String.replaceFirst fn", T("return 'banana'.replaceFirst(/a/, m -> m.start() + '/' + m.end());")),
 ("String.replaceAll fn start/empty", T("return 'abc'.replaceAll(/x*/, m -> '[' + m.start() + ']');")),
 ("String.replaceAll fn named", T("return 'k=v;a=b'.replaceAll(/(?<k>\\w)=(?<v>\\w)/, m -> m.namedGroup('v') + '=' + m.namedGroup('k'));")),
 ("String.replaceAll fn mutate", T("return 'banana'.replaceAll(/a/, m -> { m.find(); return 'X'; });")),
 ("String.replaceAll fn reset", T("return 'banana'.replaceAll(/a/, m -> { m.reset(); return 'X'; });")),
 ("String.replaceAll fn returns non-string", T("return 'banana'.replaceAll(/a/, m -> 1);")),
 ("String.replaceAll fn on StringBuilder receiver?", T("def sb = new StringBuilder('banana'); return sb.replaceAll(/a/, m -> 'o');")),
 ("Pattern.split on StringBuilder", T("return Arrays.asList(/a/.split(new StringBuilder('banana')));")),
 ("matcher on StringBuilder", T("def m = /a+/.matcher(new StringBuilder('baab')); m.find(); return m.group();")),
 ("find op on def", T("def s = 'abc'; def p = /b/; return [s =~ p, s ==~ p];")),
 ("find op non-string", T("def x = 12; return x =~ /1/;")),
 ("find op null", T("String x = null; return x =~ /1/;")),
 ("matcher null", T("return /a/.matcher(null).find();")),
]
run_cases("p12_api2", cases)
