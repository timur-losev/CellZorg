#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
# Deterministic corpus for differential tests of text analysis
# (test-oracles/AnalyzeDump.java vs. `analyze-dump`). Values are separated
# by NUL. Three parts:
#   1. hand-picked word-break cases (UAX#29 classes, emoji sequences, ...)
#   2. random mixtures drawn from class-representative pools
#   3. every Unicode scalar value, in letter / digit / self contexts
#
# Usage: python -I test-oracles/gen_analysis_corpus.py <out-file> [seed]

import random
import sys

out_path = sys.argv[1]
rng = random.Random(int(sys.argv[2]) if len(sys.argv) > 2 else 2026)

cases = [
    "The Quick-Brown fox's e-mail: 3.14, 1,000 U.S.A. foo_bar",
    "can't won't O'Neil l'avion rock'n'roll",
    "1.2.3 1,2,3 1.2,3 .5 5. 5.a a.5 a5 5a 1_000 1:2 a:b a::b",
    "user@example.com http://www.example.com/path?q=1 #hashtag @mention",
    "İstanbul ÉCOLE Straße ǅungla ΣΊΣΥΦΟΣ ĲSSEL",
    "שָׁלוֹם צה\"ל ת\"א א'",
    "مرحبا بالعالم ١٢٣ ۴۵۶",
    "สวัสดีครับ ສະບາຍດີ မင်္ဂလာပါ សួស្តី",
    "日本語のテキスト。東京タワー ひらがな カタカナー ｶﾀｶﾅ",
    "한국어 텍스트 ᄀᄀᄀ 각각",
    "中文文本，北京。",
    "😀 😀😀 👍🏽 👨‍👩‍👧‍👦 🇩🇪🇫🇷 #️⃣ 1️⃣ ❤️ ☺︎ a😀b 😀a",
    "école ä किष्य",
    "soft­hyphen zero​width zw‍j zw‌nj",
    "\U00010400\U00010401 \U0001D400\U0001D401 \U00020000\U00020001",
    "a·b a’b a‘b a﹒b 1٫2 a״b",
    "x‿y x⁀y snake_case __init__",
    "\t\n\r  leading and trailing  \n",
    "",
    " ",
    ".",
    "a",
    "A" * 254 + "B",
    "a" * 255,
    "a" * 256,
    "a" * 600,
    "1" * 300,
    "x " + "a" * 300 + " y",
    "a" * 254 + "\U00010400x",
    "a" * 253 + "\U00010400x",
    "\U00010400" * 200,
    ("b" * 100 + " ") * 10,
    "a" * 254 + "'" + "b" * 10,
    "a" * 255 + "'" + "b" * 10,
    "1" * 254 + ".5",
    "ア" * 300,
    "😀" * 200,
]

pools = [
    "abcxyzABCXYZéüßøÆ", "0123456789", ".,'’:;_-@/&·", " \t\n",
    "αβγΔΘΛабвгдЖЩ", "אבגדה״׳", "ابتثج٠١٢", "กขคงจ", "ລວ", "ကခ", "កខ",
    "日本中文字國", "ぁあいうゔ", "ァアイウヴーｱｲ", "가각간ᄀ까", "😀👍🏽🇩🇪❤️⃣‍",
    "́̈ि्", "­​‌⁠﻿", "\U00010400\U0001D400\U00020000",
    "‘’‛․﹒＇．٫٬։،؍߸⁄﹐﹔，；",
]
for _ in range(4000):
    n = rng.randint(1, 40)
    s = []
    for _ in range(n):
        pool = rng.choice(pools)
        s.append(rng.choice(pool))
    cases.append("".join(s))

# every scalar value in context, in chunks of 1024
chunk = []
for cp in range(0x110000):
    if cp == 0 or 0xD800 <= cp <= 0xDFFF:  # NUL separates values
        continue
    c = chr(cp)
    chunk.append(c + "a" + c + "1" + c + c + " ")
    if len(chunk) == 1024:
        cases.append("".join(chunk))
        chunk = []
if chunk:
    cases.append("".join(chunk))

with open(out_path, "w", encoding="utf-8", newline="") as f:
    f.write("\u0000".join(cases))
print(len(cases), "values")
