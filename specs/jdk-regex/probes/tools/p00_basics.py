# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box probes (specs/jdk-regex). No JDK source consulted.
import os, sys; sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from pl import run_cases
cases = [
 ("find op", "return 'abc' =~ /b/;"),
 ("matches op", "return 'abc' ==~ /b/;"),
 ("matcher group", "def m = /(a)(b)?/.matcher('ac'); m.find(); return [m.group(), m.group(1), m.group(2), m.start(2), m.end(2), m.groupCount()];"),
 ("compile error unclosed group", "return 'abc' =~ /(ab/;"),
 ("compile error dangling", "return 'abc' =~ /*a/;"),
 ("pattern toString", "return /a+b/i.toString() + '|' + /a+b/i.pattern() + '|' + /a+b/i.flags();"),
 ("matcher toString", "def m = /a+/.matcher('xaay'); def s1 = m.toString(); m.find(); return s1 + '|' + m.toString();"),
 ("limit simple", "return params.s =~ /(a+)+b/;", {"s": "a"*20}),
 ("no match found", "def m = /a/.matcher('b'); try { m.group(); return 'none' } catch (IllegalStateException e) { return e.toString() }"),
]
run_cases("p00_basics", cases)
