# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box probes (specs/jdk-regex). No JDK source consulted.
import os, sys; sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from pl import compile_errors, table
compile_errors("p16_lb2", [
 r"/(?<=(?:ab?){1,3})c/", r"/(?<=(?:a|b){1,3})c/", r"/(?<=(?:a|b){2})c/", r"/(?<=(?:a|bc){2})d/", r"/(?<=(?:ab?){2})c/", r"/(?<=(?:ab?)?)c/", r"/(?<=(?:a*){2})c/",
 r"/(?<=(?:ab){1,})c/", r"/(?<=(?:a){1,3})c/", r"/(?<=(a|b))c/", r"/(?<=(?:(?:ab){2}){2})c/", r"/(?<=(?:a+b){2})c/", r"/(?<=(?:a+){2})c/",
 "/\U0001F600(/", "/\U0001F600[/", "/\U0001F600\\y/", "/\U0001F600\U0001F600*{/", "/\U0001F600\U0001F600\\k<x>/", "/\U0001F600a{2,1}/",
])
table("p16_lbsem", [("/(?<=(?:ab){1,3})c/", "ababc"), ("/(?<=(?:ab?){1,3})c/", "abac"), ("/(?<=a+)c/", "aaac"), ("/(?<=\\X*)c/", "e\u0301c"), ("/(?<=\\X)c/", "e\u0301c"),
  ("/(?<=(?>a)*)c/", "aac"), ("/(?<=\\p{L}+)c/", "abc"), ("/(?<=[a-z]{2,3})c/", "xbc"), ("/(?<=(a){1,})b/", "aab")])
