# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box probes (specs/jdk-regex). No JDK source consulted.
# Regex limit: accumulation across operations on one Matcher, cost of
# replaceAll / replaceFirst / split / splitAsStream / String augmentations,
# and the exact error shape.
import os, sys; sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from pl import run_cases
def RMIN(op_body, label, s):
    # smallest repetition count r (1..60) at which the r-th repetition trips the limit
    src = ("def p = /a/; def m = p.matcher(params.s); int r = 0; "
           "try { for (r = 1; r <= 60; ++r) { " + op_body + " } return 'no error in 60'; } "
           "catch (Exception e) { return 'r_min=' + r + ' ' + (e.toString().contains('too many characters') ? 'LIMIT' : e.toString()); }")
    return (label + " on " + repr(s), src, {"s": s})
S = "bbbbbbbbba"
cases = [
 RMIN("m.reset(); while (m.find()) {}", "reset+findall", S),
 RMIN("m.find(0);", "find(0)", S),
 RMIN("m.replaceAll('x');", "Matcher.replaceAll", S),
 RMIN("m.replaceFirst('x');", "Matcher.replaceFirst", S),
 RMIN("m.replaceAll('$0$0');", "Matcher.replaceAll $0$0", S),
 RMIN("m.matches();", "matches", S),
 RMIN("m.usePattern(/b+/); m.reset(); m.find();", "usePattern(b+) find", S),
 # fresh-wrapper ops: each call wraps the input anew, so r never trips unless one call alone exceeds
 ("split cost vs budget", "def out = []; for (def s : params.l) { try { /a/.split(s); out.add('ok'); } catch (Exception e) { out.add('LIMIT'); } } return out;", {"l": ["a" * 5, "ba" * 5]}),
 ("limit error replaceAll(Pattern,Function)", "return params.s.replaceAll(/(a+)+b/, m -> 'x');", {"s": "a" * 30}),
 ("limit error replaceFirst(Pattern,Function)", "return params.s.replaceFirst(/(a+)+b/, m -> 'x');", {"s": "a" * 30}),
 ("limit error split", "return /(a+)+b/.split(params.s);", {"s": "a" * 30}),
 ("limit error split limit", "return /(a+)+b/.split(params.s, 2);", {"s": "a" * 30}),
 ("limit error splitAsStream", "return /(a+)+b/.splitAsStream(params.s).count();", {"s": "a" * 30}),
 ("limit error matches op", "return params.s ==~ /(a+)+b/;", {"s": "a" * 30}),
 ("limit error long input truncation", "return params.s =~ /(a+)+b/;", {"s": "a" * 70}),
 ("limit error 64 chars", "return params.s =~ /(a+)+b/;", {"s": "a" * 64}),
 ("limit error 65 chars", "return params.s =~ /(a+)+b/;", {"s": "a" * 65}),
 ("limit error empty input", "return params.s =~ /a/;", {"s": ""}),
 ("empty input matches", "return [params.s =~ /a*/, params.s ==~ /a*/, params.s =~ /$/];", {"s": ""}),
 ("empty input matcher find twice", "def m = /x*/.matcher(params.s); return [m.find(), m.find()];", {"s": ""}),
 ("asPredicate unlimited", "return /(a+)+b/.asPredicate().test(params.s);", {"s": "a" * 26}),
 ("limit catchable", "try { return params.s =~ /(a+)+b/; } catch (Exception e) { return 'caught ' + e.getMessage(); }", {"s": "a" * 30}),
 ("limit in function", "boolean f(String s) { return s =~ /(a+)+b/; } return f(params.s);", {"s": "a" * 30}),
 ("matcher wraps per call", "def p = /a/; int n = 0; for (int i = 0; i < 20; ++i) { def m = p.matcher(params.s); while (m.find()) { n++; } } return n;", {"s": "aaaa"}),
 ("String.replaceAll fn cost", "def out = []; for (def s : params.l) { try { s.replaceAll(/a/, m -> 'x'); out.add('ok'); } catch (Exception e) { out.add('LIMIT'); } } return out;", {"l": ["a" * 5, "ba" * 5]}),
]
run_cases("p21_limit", cases)
