# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box probes (specs/jdk-regex). No JDK source consulted.
import os, sys; sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from pl import table, run_cases, compile_errors
table("p14_misc", [
 ("/a #b/x", "a #b"), ("/a\\#b/x", "a#b"), ("/a\\ b/x", "a b"), ("/a{2 }/x", "aa"), ("/\\p {L}/x", "a"), ("/a + ?/x", "aaa"), ("/( ?:a)/x", "a"), ("/(? :a)/x", "a"),
 ("/[a b]/x", " "), ("/[\\ ]/x", " "), ("/a\tb/x", "ab"), ("/a\u00a0b/x", "a\u00a0b ab"), ("/a\u2028b/x", "ab"), ("/a\u000bb/x", "ab"), ("/a\u0085b/x", "ab"), ("/\\Q a \\E/x", " a "), ("/a{1, 2}/x", "aa"),
 ("/(?=a)*b/", "b"), ("/^*a/", "a"), ("/\\b+a/", "a"), ("/(?=a)+a/", "a"), ("/(a+)++a/", "aaa"), ("/(?>(a+))a/", "aaa"), ("/(a)++/", "aaa"), ("/(a|ab)++c/", "abc"),
 ("/(?d)\\Z/", "ab\r"), ("/(?d)$/", "ab\u0085"), ("/(?d)./", "\r\u0085"), ("/(?d)^/m", "a\rb"), ("/(?d)\\R/", "\r\n"),
 ("/(a|)+b/", "aab"), ("/(|a)+b/", "aab"), ("/(a|)*?b/", "aab"), ("/(?:a|b|)+/", "ab"), ("/x{2147483647}/", "xx"), ("/(?:x{0,2147483647})/", "xxx"),
 ("/a{,}/", "a{,}"), ("/a{/x", "a{"), ("/\\Ga|b/", "aab"), ("/(?<=\\G)a/", "aa"),
])
run_cases("p14_painless", [
 ("flag g", "return 'a' =~ /a/g;"), ("dup flags", "return [/a/ii.flags(), /a/iiii.flags()];"), ("empty regex //", "return 'a' =~ //;"),
 ("regex statement unused", "/a/; return 1;"), ("regex assign", "/a/ = 1; return 1;"), ("string rhs", "return 'a' =~ 'a';"), ("division", "int x = 8; int y = 2; return x / y / 2;"),
 ("regex after paren", "return ('ab') =~ /b/;"), ("regex after id", "def a = 4; def b = 2; def g = 1; return a /b/g;"),
 ("regex with slash escape", "return ['a/b' =~ /a\\/b/, /a\\/b/.pattern()];"), ("regex with newline escape", "return 'a\\nb' =~ /a\\nb/;"),
 ("regex in lambda", "return ['ab','cd'].stream().filter(s -> s =~ /b/).count();"), ("pattern as param", "boolean f(Pattern p, String s) { return p.matcher(s).find(); } return f(/b/, 'ab');"),
 ("Pattern.compile not available", "return Pattern.compile('a');"), ("Matcher.reset(String) not available", "def m = /a/.matcher('a'); m.reset('b'); return 1;"),
 ("Matcher.results not available", "def m = /a/.matcher('a'); return m.results().count();"), ("Matcher.appendReplacement not available", "def m = /a/.matcher('a'); m.find(); m.appendReplacement(new StringBuilder(), 'x'); return 1;"),
 ("Pattern.matcher typed", "Pattern p = /a/; Matcher m = p.matcher('a'); return m.matches();"),
 ("String.matches not available", "return 'a'.matches('a');"), ("String.split(String) not available", "return 'a,b'.split(',');"), ("String.replaceAll(String,String) not available", "return 'a'.replaceAll('a', 'b');"),
 ("Pattern.namedGroups not available", "return /(?<a>x)/.namedGroups();"), ("Matcher.hasMatch not available", "def m = /a/.matcher('a'); return m.hasMatch();"),
 ("Pattern.asMatchPredicate not available", "return /a/.asMatchPredicate().test('a');"), ("Matcher.toMatchResult not available", "def m = /a/.matcher('a'); m.find(); return m.toMatchResult().group();"),
 ("Matcher.start(String) not available", "def m = /(?<x>a)/.matcher('a'); m.find(); return m.start('x');"),
 ("bad regex runtime position", "def x = 1;\nreturn 'abc' =~ /a(b/;"), ("bad regex in function", "boolean f() { return 'a' =~ /[a/; } return f();"),
 ("unused but bad regex", "if (false) { return 'a' =~ /(?<=a+b*c{2,}(d|e)*)x/; } return 1;"),
 ("too complex compile?", "return 'a' =~ /(?<=(a|b)+)c/;"),
])
