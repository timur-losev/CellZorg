# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box probes (specs/jdk-regex). No JDK source consulted.
import os, sys; sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from pl import run_cases, table
E = "\U0001F600"
def T(body):
    return "try { " + body + " } catch (Exception e) { return 'EXC ' + e.toString(); }"
run_cases("p18_surr", [
 ("find(1) lone low", T("def m = /\\uDE00/.matcher(params.s); return [m.find(1), m.find(1) ? m.start() + '-' + m.end() : 'no'];"), {"s": E}),
 ("find(1) dot", T("def m = /./.matcher(params.s); return m.find(1) ? m.start() + '-' + m.end() : 'no';"), {"s": E}),
 ("find(1) [^x]", T("def m = /[^x]/.matcher(params.s); return m.find(1) ? m.start() + '-' + m.end() : 'no';"), {"s": E + "a"}),
 ("region(1,2) dot", T("def m = /./.matcher(params.s); m.region(1,2); return m.find() ? m.start() + '-' + m.end() : 'no';"), {"s": E}),
 ("region(0,1) dot", T("def m = /./.matcher(params.s); m.region(0,1); return m.find() ? m.start() + '-' + m.end() : 'no';"), {"s": E}),
 ("region(0,1) high", T("def m = /\\uD83D/.matcher(params.s); m.region(0,1); return m.find() ? m.start() + '-' + m.end() : 'no';"), {"s": E}),
 ("lookingAt region(1,2) low", T("def m = /\\uDE00/.matcher(params.s); m.region(1,2); return m.lookingAt();"), {"s": E}),
])
table("p18_surr_t", [("/\\uDE00|x*/", E), ("/x*|\\uDE00/", E), ("/\\uDE00|(?:)/", E + "a"), ("/(?=\\uDE00)/", E), ("/(?<=\\uD83D)/", E), ("/\\B/", E), ("/(?<=\\uD83D)./", E + "b"),
  ("/[\\uDE00]|y*/", E), ("/\\p{Cs}|y*/", E), ("/.|y*/", "y" + E), ("/\\X|y*/", E), ("/(?:)/", E)])
