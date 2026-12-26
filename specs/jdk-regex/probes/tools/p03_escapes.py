# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box probes (specs/jdk-regex). No JDK source consulted.
import os, sys; sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from pl import table
table("p03_escapes", [
 (r"/\t\n\r\f\a\e/", "\t\n\r\f\x07\x1b"),
 (r"/\cA\c@\c?\c[\ca\cé/", "\x01\x00\x7f\x1b\x21\u00a9"),
 (r"/\c?/", "\x7f"), (r"/\ca/", "!"), (r"/\cé/", "\u00a9"), (r"/\c1/", "q"),
 (r"/\x41\xe9\xFF/", "A\u00e9\u00ff"),
 (r"/\x{41}\x{1F600}/", "A\U0001F600"), (r"/\x{0}/", "\x00"),
 (r"/\u0041\u00e9/", "A\u00e9"),
 (r"/\uD83D\uDE00/", "\U0001F600"), (r"/\uD83D/", "\U0001F600 \ud83d"), (r"/\uDE00/", "\U0001F600 \ude00"),
 (r"/\0101\077\00\0400\0777\0378/", "A?\x00 0?7\x1f8"),
 (r"/\Q.*\E+/", ".*.*"), (r"/\Q.*/", "a.*"), (r"/a\Q\E+/", "aaa"), (r"/\Qa\E+/", "aaa"), (r"/\Qab\E+/", "abbb"),
 (r"/\Q\\E/", "\\"), (r"/x\Q\E*/", "xxx"),
 (r"/\.\*\\\/\-\ \@\_\<\'\"/", ".*\\/- @_<'\""),
 (r"/\é\Ω/", "\u00e9\u03a9"),
 (r"/\1/", "a"), (r"/\9/", "9"), (r"/(a)\2/", "aa a2"), (r"/\8/", "8"),
 (r"/(a)\10/", "aa0 a10"), (r"/(a)\11/", "aa1"),
 (r"/(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)\10/", "abcdefghijj abcdefghija0"),
 (r"/(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)\11/", "abcdefghija1"),
 (r"/\1(a)/", "aa"), (r"/(a\1)/", "aa"),
 (r"/\N{LATIN SMALL LETTER A}\N{latin small letter a}\N{GRINNING FACE}/", "aa\U0001F600"),
 (r"/[\N{DIGIT ONE}-\N{DIGIT THREE}]+/", "0123"),
 (r"/{1}a/", "aa"), (r"/x{0}y/", "xy"), (r"/a{1}{2}/", "aaa"), (r"/(?:a{1}){2}/", "aaa"), (r"/a{2}{2}/", "aaaaaa"),
 (r"/a{0,0}b/", "ab"), (r"/(?-)a(?)/", "a"),
 (r"/\Q\E/", "ab"),
])
