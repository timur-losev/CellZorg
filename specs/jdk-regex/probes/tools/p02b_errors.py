# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box probes (specs/jdk-regex). No JDK source consulted.
import os, sys; sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from pl import compile_errors
compile_errors("p02b_errors", [
 r"/\N{LATIN SMALL LETTER A/", r"/\N{LATIN SMALL LETTER A}/", r"/\N{latin small letter a}/",
 r"/\N{U+0041}/", r"/\N{}/", r"/[\N{DIGIT ONE}-\N{DIGIT NINE}]/",
 r"/\1/", r"/\9/", r"/(a)\2/", r"/\8/", r"/\_/", r"/\@/", r"/\ /", r"/\-/", r"/\</", r"/\>/", r"/\'/", r'/\"/',
 r"/\é/", r"/\ä/", r"/\Ω/", r"/\1a/", r"/\00/", r"/\077/", r"/\0777/", r"/\0378/",
 r"/\cA/", r"/\c@/", r"/\c?/", r"/\cé/", r"/\c\\/",
 r"/\x{0}/", r"/\x{10FFFF}/", r"/\x{0000000041}/", r"/\x41/", r"/\xFF/", r"/\xfF/",
 r"/\u0041/", r"/\u00e9/", r"/\uFFFF/", r"/\uDBFF\uDFFF/", r"/\u+0041/",
 r"/(?<a>x)(?<b>y)\k<a>\k<b>/", r"/(?<aB9>x)/", r"/(?<A>x)/", r"/(?<a>x)|(?<b>y)/",
 r"/(?i:a)/", r"/(?i-s:a)/", r"/(?-i:a)/", r"/(?:)/", r"/(?i)/", r"/(?idmsuxU)/", r"/(?c)/", r"/(?l)/",
 r"/(?>a)/", r"/(?=)/", r"/(?<=)/", r"/(?<!)/", r"/(?!)/", r"/(?<=ab|c{2,3}|d?)e/",
 r"/(?<=a(?=b)c)d/", r"/(?<=a(?<=b))c/", r"/(?<=(?>a+))b/", r"/(?<=\b)a/", r"/(?<=\R)a/", r"/(?<=\X)a/", r"/(?<=a.*b)c/",
 r"/(?<=[a-c]{2,}?)d/", r"/(?<=a++)b/", r"/(?<=(a)*)b/", r"/(?<=(?:a|b)*)c/", r"/(?<=(a|bc)*)d/", r"/(?<=(a|b)*)d/", r"/(?<=(ab)*)d/",
 r"/(?<=(?:ab)+)d/", r"/(?<=x(?:ab)+)d/",
 r"/[a-z&&[^aeiou]]/", r"/[[:alpha:]]/", r"/[\p{L}--\p{Lu}]/", r"/[a-c-e]/", r"/[a-\]]/", r"/[\[-\]]/", r"/[\Q]\E]/", r"/[a-\Qz\E]/",
 r"/[\b]/", r"/[\B]/", r"/[\A]/", r"/[\R]/", r"/[\X]/", r"/[\h]/", r"/[\v]/", r"/[\k<a>]/", r"/[\1]/", r"/[\Q\E]/", r"/[\Q]/",
 r"/\Q\E/", r"/\Q\\E/", r"/a{0}/", r"/a{0,0}/", r"/a{3}?/", r"/a{3}+/", r"/a{3,}+/", r"/(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)\10/", r"/(a)\10/", r"/(a)\11/",
 r"/a#b/x", r"/a b/x", r"/[a b]/x", r"/a\ b/x", r"/(?x)a b/", r"/a#(/x", r"/(?x)a#(/", r"/a{ 2 }/x", r"/a{2 }/x", r"/a { 2}/x", r"/\p {L}/x", r"/( ?:a)/x", r"/(? :a)/x", r"/a + ?/x", r"/[a -z]/x",
 r"/(a/l", r"/*/l", r"/\y/l", r"/[/li",
 r"/a/c", r"/(a/c", r"/a/cilmsUux",
])
