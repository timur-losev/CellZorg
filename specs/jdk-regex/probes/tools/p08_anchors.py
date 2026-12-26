# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box probes (specs/jdk-regex). No JDK source consulted.
import os, sys; sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from pl import table
T = "a\nb\r\nc\rd\u0085e\u2028f\u2029g\n"
rows = []
for lit in ["/^/", "/$/", "/^/m", "/$/m", "/(?d)^/m", "/(?d)$/m", "/(?d)$/", "/\\A/", "/\\z/", "/\\Z/", "/(?d)\\Z/", "/^./m", "/.$/m", "/^$/m"]:
    rows.append((lit, T))
for s in ["ab", "ab\n", "ab\n\n", "ab\r\n", "ab\r", "ab\u0085", "ab\u2028", "ab\n\r", "\n", "", "\r\n", "ab\r\n\n"]:
    rows += [("/$/", s), ("/\\Z/", s), ("/b$/", s), ("/$/m", s), ("/^/m", s)]
rows += [("/(?d)$/", "ab\r\n"), ("/(?d)$/", "ab\n"), ("/(?d)^/m", "a\r\nb"), ("/(?d)$/m", "a\r\nb\r\n")]
rows += [("/^/m", "a\r\nb"), ("/$/m", "a\r\nb"), ("/^$/m", "\r\n"), ("/^/m", "\r\n"), ("/$/m", "\r\n\r\n"), ("/(?m)^b/", "a\rb"), ("/a$\\n/", "a\nb"), ("/a$\\r\\n/", "a\r\n"), ("/a$./s", "a\nb"), ("/a$/", "a\nb")]
rows += [("/\\b/", "ab cd"), ("/\\B/", "ab cd"), ("/\\b/", ""), ("/\\B/", ""), ("/\\b/", " "), ("/\\b/", "é"), ("/\\b/U", "é"), ("/\\b/", "a\u0301b"), ("/\\b/", "a_b-c"),
         ("/\\b/", "1a"), ("/\\b/", "\U0001F600a"), ("/\\b/", "a\U00010400"), ("/\\b/U", "a\U00010400"), ("/\\b/", "\u0660"), ("/\\b/U", "\u0660"), ("/\\b/", "a\u200db"),
         ("/\\b/", "\u00e9a"), ("/\\bé/", "\u00e9"), ("/\\Bé/", "\u00e9"), ("/a\\b/", "a\u00e9"), ("/a\\b/U", "a\u00e9"), ("/\\b/", "\u0300"), ("/\\b/", "a\u0300"), ("/\\b/U", "a\u0300"),
         ("/\\b/", "\u2160"), ("/\\b/", "\u00aa"), ("/\\b/", "\u4e00"), ("/\\w\\b/", "\u4e00"), ("/\\b\\w/", "x\u4e00y")]
rows += [("/\\b{g}/", "e\u0301x"), ("/\\b{g}/", "\r\nab"), ("/\\b{g}/", "\U0001F1FA\U0001F1F8\U0001F1EB"), ("/\\b{g}/", ""), ("/\\b{g}/", "\U0001F468\u200d\U0001F469"),
         ("/\\X/", "e\u0301x\r\n\U0001F1FA\U0001F1F8\U0001F1EB"), ("/\\X/", "\u1100\u1161\u11a8a"), ("/\\X/", "\U0001F468\u200d\U0001F469\U0001F3FB"), ("/\\X/", "\ud800a\u0301"), ("/\\X/", "\u0600a"), ("/\\X/", "a\u0903b")]
rows += [("/\\R/", "a\r\nb\n\rc\u000bd\u000ce\u0085f\u2028g\u2029"), ("/\\R\\n/", "\r\n"), ("/\\R{2}/", "\r\n\n"), ("/^\\R$/", "\r\n"), ("/\\R+/", "\r\n\r\n"), ("/(?>\\R)\\n/", "\r\n"), ("/\\R\\r/", "\r\r\n")]
rows += [("/\\Ga/", "aab"), ("/\\G\\w/", "ab cd"), ("/a|\\G/", "xa"), ("/\\G/", "ab")]
table("p08_anchors", rows)
