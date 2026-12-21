# JDK word BreakIterator (`getWordInstance(Locale.ROOT)`): behavioural spec

Method: **clean-room, black-box**. No JDK source code was read. That excludes
`src.zip`, the OpenJDK sources, decompiled classes and the rule or data files
inside the JDK's `lib/modules`. Every rule below was inferred from the observable
behaviour of the public `java.text.BreakIterator` API. The only public documents
used were the `java.text.BreakIterator` Javadoc and Unicode UAX #29, and UAX #29
served only for the comparison in §7.

The JDK observed is the one bundled with the Elasticsearch 9.6.0 distribution.
`java -version`:

```
openjdk version "27.0.1.1" 2026-11-17
OpenJDK Runtime Environment (build 27.0.1.1+4-22)
OpenJDK 64-Bit Server VM (build 27.0.1.1+4-22, mixed mode, sharing)
```

Conventions:
- Offsets are UTF-16 code-unit offsets, as in the Java API.
- The rules work on **code points**. Every code point gets one class letter
  (§2). A supplementary character counts as a single unit.
- `B=[...]` lists the forward boundaries: `first()`, then `next()` until `DONE`.
  A "word instance" returns boundaries around every word, every whitespace run
  and every punctuation character. It does not report which segments are words.

---

## 1. Summary

- Letters, together with the digits that follow them, form words:
  - letter runs (`hello`);
  - mixed letter and digit runs (`a1b`, `x2`).
- Some characters join two letters: `'`, `.`, `-`, `_`, U+00AD, `"` and the
  dashes and connectors of class G. Examples: `can't`, `e-mail`, `foo_bar`,
  `a.b`, `a"b`.
- Some characters join two digits: `'`, `.`, `,`, `"` and U+066B. Examples:
  `3.14`, `1,000,000`, `1.2.3`, `1'2`.
- A leading `.` or currency sign joins a following number (`.5`, `$100`,
  `฿100`). A trailing `%`, `&`, `¢`, `‰`, `‱` or U+066A joins the number before
  it (`100%`, `5¢`).
- A trailing joiner is not part of the word: `U.S.A.` → `[U.S.A][.]`,
  `a.b.c.` → `[a.b.c][.]`, `1,2,3,` → `[1,2,3][,]`.
- Script runs:
  - Han ideographs U+4E00–U+9FA5, U+F900–U+FA2D and U+3005 form runs;
  - hiragana forms runs, and so does katakana;
  - U+30FC, U+30FB, U+309B and U+309C join either kana;
  - the voicing marks U+3099 and U+309A extend kana.
  These runs do not mix with Latin letters (`中文abc` → `[中文][abc]`).
  - CJK Extension A/B and later ideographs (U+3400…, U+20000…) are ordinary
    **letters**, so they join Latin letters.
  - Thai, Lao, Khmer and Myanmar are ordinary letters. There is no dictionary
    segmentation, so a run of Thai letters is a single word.
- Whitespace (class S) runs are one segment, extended by combining and format
  characters. A whitespace run followed by a line terminator (`\n`, `\r`,
  `\r\n`, U+000C, U+2028, U+2029) is **one** segment that includes the
  terminator.
  - `\r\n`, `\r\u000C`, `\r\u2028` and `\r\u2029` are single segments.
  - Two terminators in a row are two segments (`\n\n` → `[\n][\n]`).
- Each other punctuation or symbol character is its own segment, extended by
  E, X and U characters. This includes every emoji, and each regional indicator
  separately.
- Format characters (class X: ZWSP, ZWJ, ZWNJ, LRM/RLM, WJ, BOM, tags, etc.) are
  transparent everywhere. At the start of a segment they attach to whatever
  follows.
- A combining mark (E) extends most kinds of segment, but not all of them
  (§3.3). An E at the very start of a segment stands alone, and only X characters
  extend it: `\u0301\u0301a` → `[\u0301][\u0301][a]`.
- Empty text: `first()` = 0 and `next()` = DONE. Whitespace-only text is one
  segment (`"   "` → `[0,3]`).

---

## 2. Character classes

The authoritative table is `probes/word/classes.tsv`. Its format is:

- the class letter;
- a TAB, then the representative as hex;
- a TAB, then space-separated hex ranges.

It covers every code point except the surrogates. It was built from an
exhaustive per-code-point scan with 44 templates, recorded in
`probes/word/scan.txt`. Two checks confirmed it:

- 300,000 random member substitutions, with 0 mismatches;
- lone high and low surrogates substituted for O, 100,000 each, with 0
  mismatches.

| Class | Meaning | Members (summary; the TSV is exact) |
|---|---|---|
| `S` | space | U+0009, U+0020, U+00A0, U+1680, U+2000–U+200A, U+202F, U+205F, U+3000 |
| `F` | line feed | U+000A |
| `V` | other line/page breaks | U+000C, U+2028, U+2029 |
| `R` | carriage return | U+000D |
| `Q` | double quote | `"` U+0022 |
| `H` | apostrophe | `'` U+0027 (**not** U+2019, which is O) |
| `M` | comma | `,` U+002C |
| `J` | hyphen-minus | `-` U+002D |
| `D` | full stop | `.` U+002E |
| `W` | low line | `_` U+005F |
| `B` | soft hyphen | U+00AD |
| `G` | dashes and connectors | U+058A, U+05BE, U+1400, U+1806, U+2010–U+2015, U+2027, U+203F–U+2040, U+2054, U+2E17, U+2E1A, U+2E3A–U+2E3B, U+2E40, U+2E5D, U+301C, U+3030, U+30A0, U+FE31–U+FE34, U+FE4D–U+FE4F, U+FE58, U+FE63, U+FF0D, U+FF3F, U+10D6E, U+10EAD |
| `I` | Arabic decimal separator | U+066B |
| `T` | danda | U+0964, U+0965 |
| `y` | prefix currency | general category Sc, plus `#` U+0023 and `$` (21 ranges, e.g. `# $ £ ¤ ¥ ฿ € ₹`) |
| `p` | postfix | `%` U+0025, `&` U+0026, `¢` U+00A2, U+066A, `‰` U+2030, `‱` U+2031 |
| `N` | digit/number | Nd, Nl, No |
| `L` | letter | L* (all letter categories), Mc, the CJK Extension and compatibility ideographs **not** in C, Thai, and some unassigned supplementary ranges (see the TSV) |
| `C` | kanji | U+3005, U+4E00–U+9FA5, U+F900–U+FA2D |
| `A` | hiragana | U+3041–U+3094, U+309D–U+309E |
| `K` | katakana | U+30A1–U+30FA, U+30FD–U+30FE |
| `U` | kana voicing marks | U+3099–U+309A |
| `P` | kana joiners | U+309B–U+309C, U+30FB–U+30FC |
| `E` | combining | Mn, Me (except the supplementary run-end code points listed under c) |
| `X` | format | U+0600–U+0605, U+061C, U+06DD, U+070F, U+0890–U+0891, U+08E2, U+180E, U+200B–U+200F, U+202A–U+202E, U+2060–U+2064, U+2066–U+206F, U+FEFF, U+FFF9–U+FFFB, U+13430–U+1343E, U+1BCA0–U+1BCA2, U+1D173–U+1D179, U+E0020–U+E007E |
| `c` | control | U+0000–U+0008, U+000B, U+000E–U+001F, U+007F–U+009F, plus U+110BD, U+110CD, U+1343F, U+1BCA3, U+1D17A, U+E0001, U+E007F |
| `O` | other | all remaining punctuation and symbols (incl. `! ? ; : / @ * ( ) [ ] ’ “ ” …`, emoji), Cn, Co, and **lone surrogates** |
| `Z` | U+FFFF | U+FFFF only |

---

## 3. Forward segmentation

### 3.1 Restart property

The next boundary after position `p` depends only on the text from `p` on. The
forward list is `0, next(0), next(next(0)), …, n`.

### 3.2 The scan from `p`

Start in state `START` with `acc` unset. For each code point `i ≥ p` with class
`c`:

1. If `c = Z` (U+FFFF), the result is `acc` if it is set, otherwise `p+1`.
2. Look up `δ(state, c)`. If the transition is missing (written "sink"), stop.
3. Otherwise move to the new state and advance with `i += 1`. If the new state is
   accepting, set `acc = i`.

When the scan stops or reaches the end of the text, the result is `acc` if it is
set, otherwise `p+1`.

Every state accepts except **NUMMID** and **ALPHAMID**. Every transition not
listed below is "sink".

| state | transitions |
|---|---|
| **START** | S→SPACE; F, V, B, E, c→SINGLE; R→CR; O, Q, p, H, M, J, W, G, I, T→OTHER; y, D→PREFIX; N→NUM; L→ALPHA; C→KANJI1; A→HIRA1; K→KATA1; U→VOICED; P→KANAJOIN; **X→START** (stays) |
| **SPACE** | S, E, X, U→SPACE; F, V→SINGLE; R→CR |
| **SINGLE** | X→SINGLE |
| **CR** | F, V→SINGLE; X→CR |
| **OTHER** | E, X, U→OTHER |
| **PREFIX** | N→NUM; E, U→OTHER; X→PREFIX |
| **NUM** | N, E, X, U→NUM; L→ALPHA; Q, H, M, D, I→NUMMID; p→SINGLE |
| **NUMMID** (not accepting) | N→NUM; X→NUMMID |
| **ALPHA** | L, E, X, U→ALPHA; N→NUM; Q, H, J, D, W, B, G→ALPHAMID; T→ALPHADANDA |
| **ALPHAMID** (not accepting) | L→ALPHA; X→ALPHAMID |
| **ALPHADANDA** | N→NUM; X→ALPHADANDA |
| **KANJI1** | C→KANJI; E, U→OTHER; X→KANJI1 |
| **KANJI** | C, X→KANJI |
| **HIRA1** | A, P→HIRA; E→OTHER; U, X→HIRA1 |
| **HIRA** | A, U, P, X→HIRA |
| **KATA1** | K, P→KATA; E→OTHER; U, X→KATA1 |
| **KATA** | K, U, P, X→KATA |
| **VOICED** | A→HIRA; K→KATA; U, P, X→VOICED |
| **KANAJOIN** | A→HIRA; K→KATA; P→VOICED; U, X→KANAJOIN; E→OTHER |

The machine was learned black-box with an L*/Nerode procedure over the 28
classes. The tables at suffix depth 2 and depth 3 were identical, giving 20
states including the sink. It was validated with 0 mismatches against about
300,000 JDK segmentations: all short strings plus random strings up to length
20, with U+FFFF included. The raw learned table is
`probes/word/forward-machine.txt`. Its states map to the names above as
follows:

| learned state | name | learned state | name |
|---|---|---|---|
| q0 | START | q10 | KATA1 |
| q1 | SPACE | q11 | VOICED |
| q2 | SINGLE | q12 | KANAJOIN |
| q3 | CR | q13 | sink |
| q4 | OTHER | q14 | NUMMID |
| q5 | PREFIX | q15 | ALPHAMID |
| q6 | NUM | q16 | ALPHADANDA |
| q7 | ALPHA | q17 | KANJI |
| q8 | KANJI1 | q18 | HIRA |
| q9 | HIRA1 | q19 | KATA |

### 3.3 Consequences worth stating explicitly

- **Fallback.** A joiner that is not followed by the right character is cut off
  by the fallback to `acc`. `a.` → `[a][.]`; `1,a` → `[1][,][a]`; `a'` → `[a][']`.
- **Letters and digits.**
  - Letters continue into digits, and digits continue into letters: `a1b2` is
    one word.
  - Joiners depend on the class of the character just before the joiner:
    `a.1` → `[a][.1]` (`.` followed by a digit is a PREFIX at a new segment),
    while `1.a` → `[1][.][a]`.
- **Hyphen, underscore and the dash/connector class G join letters only.**
  `x_1` → `[x][_][1]`; `1-2` → `[1][-][2]`; `foo--bar` → `[foo][-][-][bar]`;
  `__a` → `[_][_][a]`.
- **Danda.** A danda directly after a letter belongs to the word (`a।` is one
  segment), and digits may follow it (`a।1` is one segment). A letter after it
  starts a new word (`a।b` → `[a।][b]`).
- **Combining marks** extend these segments:
  - SPACE, OTHER, NUM and ALPHA;
  - the first character of a kanji or kana segment (`カ\u3099`), where the mark
    turns the segment into an OTHER-like one.

  They do **not** extend multi-character kanji or kana runs, a lone line
  terminator, a combining mark at segment start, NUMMID or ALPHAMID. Examples:
  `漢字\u0301` → `[漢字][\u0301]`; `\n\u0301` → `[\n][\u0301]`.
- **Whitespace with a combining mark.** `" \u0301"` is one segment (SPACE
  accepts E).

---

## 4. Forward examples (UTF-16 offsets)

These are taken from `probes/word/w1.*`, `w2_edges.*` and `w3_claims.*`. The
model reproduces all 93 lines.

| input | B | segments |
|---|---|---|
| `can't stop` | 0,5,6,10 | `[can't][ ][stop]` |
| `U.S.A. is` | 0,5,6,7,9 | `[U.S.A][.][ ][is]` |
| `3.14 and 1,000,000 and 1.2.3` | 0,4,5,8,9,18,19,22,23,28 | numbers whole |
| `a.b a..b a,b 1,a a,1 1.a a.1` | 0,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,28 | `[a.b][ ][a][.][.][b][ ][a][,][b][ ][1][,][a][ ][a][,][1][ ][1][.][a][ ][a][.1]` |
| `foo_bar foo-bar foo--bar -5 5-` | 0,7,8,15,16,19,20,21,24,25,26,27,28,29,30 | `[foo_bar][ ][foo-bar][ ][foo][-][-][bar][ ][-][5][ ][5][-]` |
| `e-mail co-op x_1 _x x_` | 0,6,7,12,13,14,15,16,17,18,19,20,21,22 | `[e-mail][ ][co-op][ ][x][_][1][ ][_][x][ ][x][_]` |
| `hello   world\t\tx` | 0,5,8,13,15,16 | whitespace runs |
| `a\r\nb a\n\nb a\r\rb` | 0,1,3,4,5,6,7,8,9,10,11,12,13,14 | `[a][\r\n][b][ ][a][\n][\n][b][ ][a][\r][\r][b]` |
| `a  b` / `a\t b` | 0,1,3,4 | |
| `.,;` / `!!!` / `--` / `...` / `?!` | one per char | |
| `a--b` | 0,1,2,3,4 | |
| `a-b-c` / `a_b_c` / `a'b'c` | 0,5 | one |
| `'a'` | 0,1,2,3 | |
| `1'2` | 0,3 | one |
| `a.b.c.` / `1.2.` / `1,2,3,` | 0,5,6 / 0,3,4 / 0,5,6 | trailing joiner split |
| `.5` / `5.` / `,5` | 0,2 / 0,1,2 / 0,1,2 | |
| `a:b` / `a/b` / `a\u2019b` | 0,1,2,3 | split |
| `a\u02BCb` | 0,3 | U+02BC is a letter (Lm) |
| `a@b.com` | 0,1,2,7 | `[a][@][b.com]` |
| `http://x.y/z` | 0,4,5,6,7,10,11,12 | |
| `1\u00A0000` | 0,1,2,5 | NBSP splits |
| `a\u2010b` / `a\u203Fb` | 0,3 | G joins letters |
| `$100 100% #1 \u00A35 5\u00A2 \u20AC5` | 0,4,5,9,10,12,13,15,16,18,19,21 | prefix/postfix joined |
| `a"b 1"2 "quoted"` | 0,3,4,7,8,9,15,16 | `[a"b][ ][1"2][ ]["][quoted]["]` |
| `it's 'quoted' rock'n'roll` | 0,4,5,6,12,13,14,25 | |
| `x\u00ADy x\u200By x\u200Dy x\uFEFFy x\u2060y` | 0,3,4,7,8,11,12,15,16,19 | each `x?y` one word |
| `e\u0301t\u00E9 \u0301a` | 0,4,6,7 | `[e\u0301t\u00E9][ \u0301][a]` |
| `\u0301` / `\u0301\u0301a` | 0,1 / 0,1,2,3 | |
| `\u200B` / `\u200Ba` | 0,1 / 0,2 | |
| `a\u0964b a\u0964 \u0964b` | 0,2,3,4,6,7,8,9 | `[a।][b][ ][a।][ ][।][b]` |
| `1\u066B5 1\u066C5` | 0,3,4,5,6,7 | U+066B joins digits, U+066C does not |
| `a\u0000b` | 0,1,2,3 | |
| `a\u2029b a\u2028b a\u000Cb a\u0085b` | 0,1,…,15 | each char separate (U+0085 is c) |
| `\u0E2A\u0E27\u0E31\u0E2A\u0E14\u0E35\u0E04\u0E23\u0E31\u0E1A` | 0,10 | Thai run is one word |
| `\u0E3F100` / `\u0E51\u0E52\u0E53 \u0E01` | 0,4 / 0,3,4,5 | |
| `\u4E2D\u6587\u5B57\u7B26 \u4E2D\u6587abc` | 0,4,5,7,10 | `[中文字符][ ][中文][abc]` |
| `\u3072\u3089\u304C\u306A\u30AB\u30BF\u30AB\u30CA\u6F22\u5B57` | 0,4,8,10 | `[ひらがな][カタカナ][漢字]` |
| `\u30AB\u30FC\u30C9 \u3042\u30FC \u30AB\u3099 \u3042\u309B` | 0,3,4,6,7,9,10,12 | |
| `\u3099a` / `x\u3099` | 0,1,2 / 0,2 | |
| `\U{1F600}\U{1F600} a\U{1F600}b \U{1F44D}\U{1F3FD}` | 0,2,4,5,6,8,9,10,12,14 | each emoji alone; skin tone split |
| `\U{1F1EF}\U{1F1F5}` | 0,2,4 | regional indicators split |
| `\U{1F468}\u200D\U{1F469}` | 0,3,5 | ZWJ attaches left (X transparent), then split |
| `\u2764\uFE0F` | 0,2 | |
| `\U{20000}\U{20001} \u3400\u3401` | 0,4,5,7 | Ext B / Ext A are letters |
| `1\U{1D7CE}2` / `a\U{1D400}b` / `\U{10400}\U{10428}` | 0,4 | supplementary digit/letters |
| `a\U{E0041}b` | 0,4 | tag character is X |
| `\uD800a` / `a\uDC00b` | 0,1,2 / 0,1,2,3 | lone surrogates are O |
| `a\uFFFFb` | 0,1,2,3 | |
| ` \nx` / `  \r\nx` | 0,2,3 / 0,4,5 | whitespace absorbs the line terminator |
| `\r\u000Cx` / `\r\u2029x` | 0,2,3 | |
| `\n\u0301` / `\u6F22\u5B57\u0301` | 0,1,2 / 0,2,3 | mark not absorbed |
| `\u30AB\u0301\u30AB` | 0,2,3 | |
| `\u3042\u3042\u3099` | 0,3 | |
| `a1b2` / `a\u09641` / `\u3400a` / `x\u0301\u0301y` | 0,n | one word |
| `a'` / `a\u00AD` / `5$` | 0,1,2 | |
| `a$5` | 0,1,3 | `[a][$5]` |
| `\u200B\u200B a` | 0,3,4 | leading format chars attach to the space |

---

## 5. Random access: `following`, `preceding`, `isBoundary`, `previous`

For the word instance, every random-access result equals the forward
segmentation, at any code-point offset and in any call history. The only
exception is the mid-surrogate case in §6.

| call | result | `current` after |
|---|---|---|
| `first()` / `last()` | begin / end | same |
| `next()` | the next forward boundary after `current`, or DONE at end | result (unchanged on DONE) |
| `next(n)` | identical to n × `next()` (n > 0) or −n × `previous()` (n < 0), stopping at DONE; `next(0)` = `current()` | as those calls |
| `previous()` | the largest forward boundary < current; DONE at begin | result (unchanged on DONE) |
| `following(off)` | the smallest forward boundary > off; DONE if off == end | result, or end on DONE |
| `preceding(off)` | the largest forward boundary < off; DONE if off == begin | result, or begin on DONE |
| `isBoundary(off)` | `true` if off == begin, with no state change. Otherwise `following(off-1) == off`, with `current` moved to `following(off-1)`. That is the true boundary test, but it repositions the iterator to the next boundary when false | see left |
| any offset < begin or > end | `IllegalArgumentException` | – |

Notes:
- `next()` continues from `current` even when `current` is not a boundary.
  Since `following` and `preceding` always land on true boundaries here, that
  only happens after the §6 quirk.
- Validation: random access over 40,000 strings was compared with fresh
  iterators, and 40,000 random operation sequences on one iterator were
  compared with a model that recomputes from the forward segmentation. Both had
  0 mismatches; the sequence corpus included U+FFFF.
- Internally the iterator does use a reverse safe-point scan and a cached
  position. Those mechanisms are visible only in §6.
- **No backward-only class splits.** The sentence instance has two (sentence.md
  §6.2.1). To look for the same in the word instance, every code point was
  inserted into 30 random templates. At every offset outside the probed
  character, the fresh `following` and `preceding` results were compared with
  the forward boundaries, and the lowest index read backwards by
  `preceding(len)` was recorded.
  - Result: 0 code points with any random-access mismatch.
  - Every class in `classes.tsv` mapped to a single backward-read signature.
  - Data: `probes/word/reverse-scan.txt` and `reverse-scan-templates.txt`.
  - The templates were random, not designed per backward state as they were for
    sentences. The check is therefore weaker as a search for read-extent
    differences, but it is direct evidence that no returned offset is
    affected.

### 5.1 Text with a non-zero begin index

`setText(new StringCharacterIterator(s, begin, end, begin))` behaves exactly like
`s.substring(begin, end)` with every offset shifted by `begin`:
- context outside `[begin, end)` is invisible;
- `first()` returns begin and `last()` returns end;
- offsets outside the range raise IAE.

This was verified on 390,393 calls, and the raw output is in
`probes/begin-index.out.txt`. For example, `xxcan't stop!yy` with begin 2 and
end 13 gives `B=[2,7,8,12,13]`.

---

## 6. Supplementary characters, lone surrogates, U+FFFF, mid-surrogate offsets

- Supplementary characters are classified per code point and count as one unit.
  The forward and `previous()` boundaries never split a pair.
- Lone surrogates are class O, one unit each.
- U+FFFF (class Z):
  - In the forward scan it ends the current segment at the last accepted
    position, or forms a one-unit segment when nothing was accepted yet.
    Example: `a\uFFFFb` → `[a][\uFFFF][b]`.
  - Random access around it equals the forward segmentation.
- **Mid-surrogate offset `u`** (between the halves of a supplementary character
  whose code-point index is `li`), with a fresh iterator or with no valid cached
  position below `u`:
  - `preceding(u)` = the largest forward boundary < u. This is the true answer.
  - `following(u)` depends on where the character sits:
    - If `li == 0` (the supplementary character is the first character of the
      text), the result is the smallest forward boundary > u, the true answer.
    - Otherwise the result is **`u + 1`**, the end of that code point, **even
      when it is not a boundary**.
  - `isBoundary(u)` is always false.
  - `isBoundary(u + 1)` at the end of a supplementary character with `li > 0`
    returns **true even when `u + 1` is not a boundary**, because it is computed
    as `following(u) == u + 1`.

  Validated on every mid offset of 24,087 strings, 0 exceptions
  (`probes/word/mid-surrogate.txt`). Example from
  `probes/word/isboundary-supplementary.out.txt`, with text `a𝐀b`
  (U+1D400, forward `B=[0,4]`):

  | call | result |
  |---|---|
  | `following(2)` | 3 |
  | `isBoundary(3)` | true |
  | `following(1)` | 4 |
  | `isBoundary(1)` | false |

  For `𝐀bc` (`li = 0`), `following(1)` = 4.
- **With a valid cached position** `K < u` on the same iterator (for example
  right after `preceding(u)`), `following(u)` = the smallest boundary > u in the
  forward segmentation started at `K`, which is the true answer. This was
  verified on 7,687 mid offsets (`mid-surrogate-after-preceding.txt`).
  - The cache is the result of the last `following`, `preceding`, `previous` or
    `isBoundary`; `first`, `last` and `next` do not change it.
  - Conversely, a fake `u+1` returned by the quirk becomes the cached position.
    Later `following`/`preceding` calls at larger offsets then segment forward
    from that fake boundary.
  - The cache rules are the ones measured for the sentence instance
    (sentence.md §6.4). They are identical here, and invisible except after the
    quirk.
- Why this matters: a caller that computes `following(endOffset - 1)` for a token
  ending in a supplementary character (e.g. `𝐀`, emoji, CJK Ext B) passes a
  mid-surrogate offset.

---

## 7. Differences from UAX #29 (Word Boundaries)

| Topic | UAX #29 | JDK ROOT word instance |
|---|---|---|
| Newlines (WB3a/3b) | break before and after CR, LF, Newline (CRLF kept) | a whitespace run **absorbs** one following line terminator (`" \n"`, `"  \r\n"` are one segment). `\r` + (`\n`, U+000C, U+2028, U+2029) are one segment. A terminator is never followed by more in the same segment |
| U+0085 | Newline | control (c): own segment |
| WB3c ZWJ × ExtPict | emoji ZWJ sequences stay together | `👨\u200D👩` → `[👨\u200D][👩]` |
| WB3d | WSegSpace × WSegSpace (Zs only) | S runs include TAB; E, X and U extend whitespace |
| WB4 Extend/Format | ignored everywhere except after sot/newlines; `\u0301\u0301` at sot is one segment | X is transparent everywhere (even at sot). E extends only some states, and an E at segment start stands alone (`\u0301\u0301a` → three segments) |
| Extend set | Extend incl. Mc, Emoji_Modifier (skin tones) | Mc are **letters**. Emoji modifiers are O (`👍🏽` → two segments) |
| WB6/7 MidLetter, MidNumLet | `: · ’ ' . ‘ ’ ․ ﹒ ＇ ．` etc. | joiners between letters: `' . - _ " U+00AD` and the class G dashes/connectors. **Not** `:`, `’` (U+2019), `·` |
| Hyphen | always a break | joins letters (`e-mail`) |
| WB11/12 MidNum, MidNumLet | `, ; ; ٫ ٬ ⁄ . ' ’ …` | `. , ' "` and U+066B join digits. **Not** `;`, U+066C |
| WB13a/b ExtendNumLet (`_`, connector punctuation) | joins letters, digits and katakana on both sides (`x_1`, `__a` one word) | `_` joins only letter–letter. Other connectors (U+203F, U+FF3F, …) are class G, also letter–letter only |
| Double quote | joins only Hebrew letters (WB7b/c) | joins any letters and digits (`a"b`, `1"2`) |
| Currency / percent | no joining | prefix currency, `#` and leading `.` join a following number; `% & ¢ ‰ ‱ ٪` join a preceding number |
| Danda | break | a danda after a letter belongs to the word |
| Ideographs | no WB property: every ideograph is its own segment | U+4E00–U+9FA5, U+F900–U+FA2D and U+3005 form runs; Ext A/B/… ideographs are letters and join Latin (`\u3400a` one word) |
| Hiragana | no WB property: each char separate | runs (`ひらがな` one segment) |
| Katakana (WB13) | Katakana × Katakana (incl. U+30FC, U+3099/309A as Extend) | katakana runs; U+30FC, U+30FB, U+309B, U+309C and U+3099/309A also join hiragana runs |
| SA scripts (Thai, Lao, Khmer, Myanmar) | ALetter fallback / dictionary in implementations | letters: a whole run is one word (no dictionary in the ROOT instance) |
| Regional indicators (WB15/16) | pairs | each RI is its own segment |
| U+FFFF | Other | forces a split at the last accepted position |
| Random access | – | equal to the forward segmentation, except the mid-surrogate `following` quirk (§6) |

---

## 8. Open questions

1. **Root cause of the mid-surrogate `following` quirk.** The rule in §6 is
   exact on the corpus: `li == 0` gives the true answer, otherwise `u + 1`. It
   was found empirically. Several "split surrogate" models analogous to the
   sentence instance did **not** reproduce it. The rule was not tested for texts
   with a non-zero begin index, where "li == 0" presumably means "first character
   after begin".
2. **Class data provenance.** As for sentences, `classes.tsv` was measured on
   this JDK build. Anomalies such as supplementary unassigned code points that
   behave as letters, and supplementary Mn/Cf run-ends that behave as controls,
   suggest that the JDK's rule tables and its Unicode version are out of step.
   A different JDK build may differ.
3. **Coverage.** The forward machine was learned with suffix depth 3 and
   validated on strings up to length 20. A longer-range dependency was never
   observed, but it cannot be ruled out absolutely.

---

## 9. Probe files (`probes/`)

The tools are listed in sentence.md §10. All files are raw JDK output, with only
CRLF converted to LF.

| file | content / format |
|---|---|
| `word/w1.{in,out}.txt`, `word/w2_edges.{in,out}.txt`, `word/w3_claims.{in,out}.txt` | hand probes. Each `.out` line is `input  len=n  B=[…]  [segments]` |
| `word/classes.tsv` | the class table (§2) |
| `word/scan.txt` | per-code-point scan signatures. The header lists the templates; `X` stands for the probed code point |
| `word/forward-machine.txt` | the learned forward table, one line per state: `qN 'access string' EOF:F=k  class->state …`. A state accepts when `k` equals the length of its access string; q13 is the sink |
| `word/forward.txt` | 30,000 sampled JDK segmentations. Each line is `LETTERS b0,b1,…`, with code-point indices. Representatives: S=U+0020, F=U+000A, V=U+2029, R=U+000D, O=`*`, Q=`"`, y=`$`, p=`%`, H=`'`, M=`,`, J=`-`, D=`.`, N=`1`, L=`a`, W=`_`, B=U+00AD, E=U+0301, G=U+2010, X=U+200B, I=U+066B, T=U+0964, C=U+4E00, A=U+3042, K=U+30A2, U=U+3099, P=U+30FC, c=U+0001, Z=U+FFFF |
| `word/ops.txt` | 10,000 operation sequences on one iterator, in the same format as sentence `ops.txt` |
| `word/mid-surrogate.txt` | `LETTERS<TAB>supplementary letter indices<TAB>UTF-16 offset of each letter<TAB>following(u) for u=0..len<TAB>preceding(u)`, with a fresh iterator per call. Supplementary representatives: L=U+1D41A, N=U+1D7CE, E=U+1D167, O=U+1F600, X=U+E0041, c=U+E0001 |
| `word/mid-surrogate-after-preceding.txt` | the same, except `following(u)` was called right after `preceding(u)` on the same iterator |
| `word/reverse-scan-templates.txt`, `word/reverse-scan.txt` | `WScan` templates (class letters; the **first** `X` is the probed code point, and any later `X` is the format class representative U+200B). The output has `MISMATCH` lines (none), `SIG` lines with one backward-read entry per template (`D` = reached start, `aK`/`bK` = lowest index read after or before the probe, `x` = inside it), then `range<TAB>signature id` over all code points |
| `word/isboundary-supplementary.out.txt` | `isBoundary`/`following` at every offset of four texts with U+1D400 |
| `begin-index.out.txt` | non-zero begin index probes |
