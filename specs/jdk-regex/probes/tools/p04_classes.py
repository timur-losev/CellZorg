# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box probes (specs/jdk-regex). No JDK source consulted.
import os, sys; sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from pl import table
A = "abcdefghijklmnopqrstuvwxyz-]^[&\\. 0"
table("p04_classes", [
 (r"/[abc]/", A), (r"/[^abc]/", "abcd\n"), (r"/[a-d]/", A), (r"/[a-dm-p]/", A),
 (r"/[a-d[m-p]]/", A), (r"/[a-z&&[def]]/", A), (r"/[a-z&&[^bc]]/", "abcd"), (r"/[a-z&&[^m-p]]/", "lmnopq"),
 (r"/[a-z&&def]/", A), (r"/[a&&]/", "a&"), (r"/[&&a]/", "a&"), (r"/[a&&&&b]/", "ab&"), (r"/[a-c&&b-d&&c]/", "abcd"),
 (r"/[a&&b]/", "ab"), (r"/[ab&&bc]/", "abc"), (r"/[ab&&bc&&]/", "abc&"), (r"/[&&]/", "&a"), (r"/[a&&[]]/", "a"),
 (r"/[[a]]/", "a["), (r"/[[a][b]]/", "ab"), (r"/[a[b]c]/", "abc"),
 (r"/[^a[b]]/", "abc"), (r"/[^[a]b]/", "abc"), (r"/[^[a]]/", "ab"), (r"/[^a&&b]/", "abc"), (r"/[^a-c&&b]/", "abcd"), (r"/[^ab&&[^a]]/", "abcd"),
 (r"/[a-c&&[^b]x]/", "abcx"), (r"/[x[a-c]&&[b-d]]/", "abcdx"), (r"/[a-c[x]&&b]/", "abcx"), (r"/[^\d&&[0-5]]/", "a3"),
 (r"/[\w&&[^\d]]/", "a_1"),
 (r"/[]a]/", "]a"), (r"/[^]a]/", "]ab"), (r"/[a]]/", "a]"), (r"/[a-]/", "a-b"), (r"/[-a]/", "-a"), (r"/[a-c-e]/", "abcde-"),
 (r"/[\d-z]/", "5-za"), (r"/[%--]/", "%,-"), (r"/[a\-z]/", "a-z b"), (r"/[\[-\]]/", "[\\]^"), (r"/[.]/", "a."), (r"/[$^]/", "a$^"),
 (r"/[\Q]\E]/", "]"), (r"/[a-\Qz\E]/", "q"), (r"/[\Q^a\E]/", "^a"), (r"/[\Qa-c\E]/", "abc-"),
 (r"/[\x{1F600}]/", "\U0001F600"), (r"/[\x{1F600}-\x{1F602}]/", "\U0001F601"), (r"/[^a]/", "\U0001F600"), (r"/[\uD83D\uDE00]/", "\U0001F600 \ud83d \ude00"),
 (r"/[\uD83D]/", "\U0001F600 \ud83d"), (r"/[^\uD83D]/", "\U0001F600"), (r"/[\uDE00]/", "\U0001F600 \ude00"),
 (r"/[\h]/", " \t\u00a0x"), (r"/[\s\d]/", "a 1"), (r"/[\S]/", " a"), (r"/[^\s]/", " a"), (r"/[\W\d]/", "a!1"),
 (r"/[[:alpha:]]/", "a:lph[]x"), (r"/[a b]/x", "a b"), (r"/[a\ b]/x", "a b"), (r"/[a -c]/x", "b -"), (r"/[a#b]/x", "#b"),
 (r"/[a-c]/i", "B"), (r"/[A-C]/i", "b"), (r"/[^a]/i", "A"), (r"/[k]/i", "\u212a"), (r"/[k]/iu", "\u212a"), (r"/[a-z]/iu", "\u212a\u017f"),
 (r"/[\u212a]/i", "k"), (r"/[\u212a]/iu", "kK"), (r"/[é]/i", "\u00c9"), (r"/[é]/iu", "\u00c9"),
])
