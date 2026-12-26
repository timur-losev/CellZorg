# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box probes (specs/jdk-regex). No JDK source consulted.
import os, sys; sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from pl import compile_errors
compile_errors("p15_lb", [
 r"/(?<=(?:a)*)b/", r"/(?<=(?:[ab])*)b/", r"/(?<=(?:a{2})*)b/", r"/(?<=(a+)+)b/", r"/(?<=(?>a)*)b/", r"/(?<=\R*)b/", r"/(?<=\X*)b/", r"/(?<=(?:a|b){2,})c/",
 r"/(?<=(?:ab){2})c/", r"/(?<=(?:ab){1,3})c/", r"/(?<=(a){1,})b/", r"/(?<=[ab]+)c/", r"/(?<=.+)c/", r"/(?<=\w*\d)c/", r"/(?<=a{0,2147483647})b/", r"/(?<=(?:ab)?)c/",
 r"/(?<=(?:a|bc)?)d/", r"/(?<=(?:a|bc){0,5})d/", r"/(?<=(?i)ab+)c/", r"/(?<=\Qab\E+)c/", r"/(?<=\p{L}+)c/", r"/(?<=(?=a+)b)c/", r"/(?<=b(?!a+))c/", r"/(?<=(?<=a+)b)c/",
 r"/(?<=\b+)c/", r"/(?<=^+)c/", r"/(?<=(a)(?:b|\1))c/", r"/(?<=(?<n>a)\k<n>)c/", r"/(?<=a|b+)c/", r"/(?<=(?:a+|b))c/", r"/(?<=(?:a|b)+?)c/",
 "/a {2}/x", "/\t\tb)/", "/\U0001F600)/", "/\U0001F600\U0001F600)x/", "/(a))/", "/é)/",
])
