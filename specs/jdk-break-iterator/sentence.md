# JDK sentence BreakIterator (`getSentenceInstance(Locale.ROOT)`): behavioural spec

Method: **clean-room, black-box**. No JDK source code was read: not `src.zip`, not
OpenJDK sources, not decompiled classes, not the rule/data files inside the JDK's
`lib/modules`. All rules below were inferred from the observable behaviour of the
public `java.text.BreakIterator` API. Public documents used: the
`java.text.BreakIterator` Javadoc and Unicode UAX #29 (for the comparison only).

The JDK observed is the one bundled with the Elasticsearch 9.6.0 distribution.
`java -version` printed:

```
openjdk version "27.0.1.1" 2026-11-17
OpenJDK Runtime Environment (build 27.0.1.1+4-22)
OpenJDK 64-Bit Server VM (build 27.0.1.1+4-22, mixed mode, sharing)
```

The implementation class reported in a stack trace is
`sun.text.RuleBasedBreakIterator`. This is recorded for identification only.

Why this matters: the Elasticsearch unified highlighter cuts passages at these
boundaries. Every boundary position is therefore a contract, including the
quirky ones. The random-access results (`preceding`, `following`) are part of
that contract, and they are **not** always equal to the forward segmentation (§6).

Conventions:
- Offsets are UTF-16 code-unit offsets, as in the Java API.
- The rules work on **code points**. Each code point gets one class letter (§2),
  and a supplementary character counts as a single unit.
- Boundaries are always code-point boundaries, except for the documented
  mid-surrogate cases in §7.
- Inputs are written with Java-style escapes. `\U{1F600}` means the
  supplementary code point, which is two UTF-16 units.
- `B=[...]` lists the forward boundaries, from `first()` followed by `next()`
  until `DONE`.
- `REV=[...]` is shown only when `last()` followed by `previous()` gives a
  different set of boundaries.

---

## 1. Summary of the behaviour

- A sentence ends after a terminator together with any closing punctuation and
  whitespace that follow it. Trailing whitespace stays with the sentence before it.
- **Terminators**:
  - `!`, `?`, U+3002 `。`, U+FF01 `！` and U+FF1F `？` (class T) always end a
    sentence. This holds even before a lowercase letter, and even with no space
    in between (`end?next` → `[end?][next]`).
  - `.` and U+FF0E `．` (class A, "ATERM") end a sentence only in certain contexts
    (§4). They behave like an abbreviation-aware period with idiosyncratic rules.
  - U+0964 and U+0965 (Devanagari danda, class D) end a sentence before anything
    except whitespace and combining or format characters.
- **Separators**: the only hard separator is U+2029 PARAGRAPH SEPARATOR. There is
  always a break after it, and after any combining or format characters that
  follow it.
  - `\n`, `\r`, `\r\n`, U+000C and U+2028 are ordinary whitespace and **do not**
    end a sentence.
  - U+0085 (NEL), U+000B (VT) and NUL are "other" characters, not whitespace.
- **No other terminators**: Unicode characters that UAX #29 treats as STerm are
  not terminators here. Examples: `‼ ‽ ⁇ ⁈ ⁉`, Arabic `؟`, `۔`, Armenian `։`,
  Ethiopic `።`, Myanmar `။`, Tibetan, Mongolian, halfwidth `｡` (U+FF61), the
  ideographic comma, and all supplementary-plane terminators.
- **U+FFFF** acts as a "cannot continue" marker in both directions (§5.4, §6).
- **Empty text**: `first()` = 0, `next()` = DONE, `last()` = 0.
  `following(0)` = `preceding(0)` = DONE, and `isBoundary(0)` = true.
- **Whitespace-only text** is a single segment: `"   "` → `[0, 3]`.

---

## 2. Character classes

Every code point maps to exactly one class. The authoritative table, which covers
every code point, is `probes/sentence/classes.tsv`.

There are 15 classes. Two of them, `o` and `n`, matter **only to the backward
safe-point scan** (§6.2):
- the forward scan (§3) treats `o` exactly like `O` and `n` exactly like `N`;
- the backward scan gives each of them its own column.

An implementation that merges `o` into `O` gets wrong `preceding`, `following`
and `previous` results; see §6.2.1. Merging `n` into `N` changes only how far the
iterator reads backwards, never a returned offset.

Format of `classes.tsv`, one line per class:
- the class letter;
- TAB, then the representative code point in hex;
- TAB, then space-separated hex ranges written `a..b` or `a`.

How the table was built and checked:
- **Forward scan.** An exhaustive scan over all code points with 34 forward
  context templates (`probes/sentence/scan.txt`).
- **Backward scan.** A second exhaustive scan over all code points with 66
  templates, designed so that:
  - the backward scan reads the probed code point in every backward state;
  - a set of prefixes then separates every successor state.

  For each template it records the lowest index read backwards, whether the
  start was hit, and the `preceding(len)` result
  (`probes/sentence/reverse-scan-designed.txt`).
  - It found exactly two splits that are invisible to the forward scan: the 91
    Ps/Pi code points (now `o`) and the 128 `n` code points.
  - Every class is otherwise uniform.
  - A cross-check with 50 random templates gave the same partition
    (`reverse-scan-random.txt`).
- **Random member substitution.** 300,000 random strings, with each letter
  replaced by a random member of its class: 0 forward mismatches.
  - Caveat: the backward check in that run compared only `last()`/`previous()`,
    and members were drawn uniformly. Ps/Pi were then almost never drawn in a
    sensitive position, so the `o` split went unnoticed until the designed
    backward scan.
- **Lone surrogates.** 100,000 strings in which class O was replaced by lone
  high surrogates, and again by lone low surrogates: 0 mismatches.

| Class | Meaning | Members (summary; the TSV is exact) |
|---|---|---|
| `S` | space | U+0009, U+000A, U+000C, U+000D, U+0020, U+00A0, U+1680, U+2000–U+200A, U+2028, U+202F, U+205F, U+3000 |
| `P` | paragraph separator | U+2029 only |
| `T` | strong terminator | `!` U+0021, `?` U+003F, U+3002, U+FF01, U+FF1F |
| `D` | danda | U+0964, U+0965 |
| `A` | ambiguous terminator (period) | `.` U+002E, U+FF0E |
| `Q` | quote | `"` U+0022, `'` U+0027 |
| `C` | close | general categories Pe and Pf (87 code points, e.g. `) ] } » ’ ” › 〉 」 』 ）`) |
| `E` | extend | Mn, Me and Cf (including U+00AD, U+200B–U+200F, U+2060–U+2064, U+FEFF, U+0600–U+0605). Exception: the supplementary code points listed under N below |
| `L` | lower | general category Ll |
| `N` | numeric | Nd, Nl, No (1,924 code points; `,` and the run-end marks are in `n`) |
| `n` | numeric forward, uppercase backward | `,` U+002C, plus 122 supplementary Mn and 5 supplementary Cf code points that sit at the **end of a contiguous run** of such characters (e.g. U+101FD, U+110BD, U+110CD, U+1BCA3, U+E0001, U+E007F; 128 in all, exact list in the TSV). These look like range-boundary artefacts in the JDK's data. Forward: identical to N. Backward: identical to U (§6.2) |
| `U` | upper / other letter | Lu, Lt, Lm, Lo. Also these **unassigned** supplementary ranges: U+2A6E0–U+2A6FF, U+2B81E–U+2B81F, U+2CEAE–U+2CEAF, U+2EBE1–U+2EBEF, U+2FA1E–U+2FFFF, U+3134B–U+3134F |
| `O` | other | everything else: Cc (including NUL, U+000B, U+0085), Cn, Co, Mc, Pc, Pd, other Po (`; : …` except the ones listed above), Sc, Sk, Sm, So (emoji), and **lone surrogates** |
| `o` | opener: other forward, own column backward | general categories **Ps** (79 code points, e.g. `( [ { ‚ „ ⁅ 〈 「 『 【 （ ［ ｛ ｢`) and **Pi** (12: `« ‘ ‛ “ ‟ ‹ ⸂ ⸄ ⸉ ⸌ ⸜ ⸠`), 91 in all. This is exactly the set of Ps/Pi code points in the JDK's `Character.getType` data. Forward: identical to O. Backward: own column (§6.2) |
| `F` | U+FFFF | U+FFFF only |

Notes:
- `,` is class n, not O. In the forward scan it behaves like a digit.
- Mc (spacing combining marks) is O, not E. So a Devanagari vowel sign such as
  U+093E is "other". This only matters next to terminators.
- Lone surrogates (an unpaired U+D800–U+DFFF unit in the text) are class O. They
  count as one unit. A valid surrogate pair is one code point and takes the class
  of that code point.

---

## 3. Forward segmentation (`first()` / `next()`)

### 3.1 Restart property

The next boundary after a position `p` depends only on the text from `p`
onwards: segmentation from `p` treats `p` as the start of a segment. The forward
boundary list is therefore `b0 = 0` and `b(k+1) = next(b(k))`, where `next(p)` is
the result of the scan in §3.2 started at `p`. This was verified on all strings.

### 3.2 The scan from `p`

Positions are code-point indices `i` in `[p, n)`. Each code point has a class `c`.
For this scan, class `o` is read as `O` and class `n` as `N`.

Variables:
- `state` starts at `B`.
- `acc` (the last accepted position) starts unset.
- `mark` starts unset.
- `started` starts false.

For each `i` from `p`:

1. **Transparent extend.** If `c = E` and `started` is true, then:
   - move past it (`i += 1`);
   - if `state` is in {B, T1, T2, D1}, set `acc = i`;
   - continue with the next character.

   An `E` at the very start of the segment is **not** transparent. It is
   handled as an ordinary character in state `B`, and it stays in `B`.
2. **U+FFFF.** If `c = F`, the result is `acc` if it is set, otherwise `p + 1`.
3. Set `started = true` and look up `(state, c)` in the table below. The entry is
   one of:
   - a new state, which may also set `mark = i`;
   - `BEFORE`: the result is `i`, a break before this character;
   - `AFTER_P`: the result is `i + 1`, then advanced past any following `E`
     characters;
   - `MARK`: the result is `mark`;
   - `FALLBACK`: the result is `acc` if set, otherwise `p + 1`.
4. If the entry was a new state, move past the character (`i += 1`). If the new
   state is in {B, T1, T2, D1}, set `acc = i`.

**End of text**: if `state` is OP or OPQ, the result is `FALLBACK`. Otherwise it
is `n`, the end of the text.

Transition table. The `E` column applies only to an `E` at segment start, which
happens only in state B. "→X m" means "go to state X and set mark = position of
this character".

| state | S | P | T | D | A | Q | C | E | L | N | U | O |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| **B** (body) | B | AFTER_P | T1 | D1 | A1 | B | B | B | B | B | B | B |
| **T1** (after `!?`) | T2 | AFTER_P | T1 | BEFORE | T1 | T1 | T1 | – | BEFORE | BEFORE | BEFORE | BEFORE |
| **T2** (T + spaces) | T2 | AFTER_P | BEFORE | BEFORE | BEFORE | BEFORE | BEFORE | – | BEFORE | BEFORE | BEFORE | BEFORE |
| **D1** (danda + spaces) | D1 | BEFORE | BEFORE | BEFORE | BEFORE | BEFORE | BEFORE | – | BEFORE | BEFORE | BEFORE | BEFORE |
| **A1** (after `.`) | AS | AFTER_P | T1 | →OP m | A1 | AQ | A1 | – | B | B | B | →OP m |
| **AQ** (`.` + quote) | AS | AFTER_P | T1 | →OPQ m | A1 | AQ | A1 | – | BEFORE | B | BEFORE | →OPQ m |
| **AS** (`.` + 1 space) | ASS | AFTER_P | T1 | →OP m | A1 | →OP m | B | – | B | B | BEFORE | →OP m |
| **ASS** (`.` + quote+space or 2+ spaces) | ASS | AFTER_P | T1 | →OPQ m | A1 | →OPQ m | B | – | BEFORE | B | BEFORE | →OPQ m |
| **OP** (opener run) | B | AFTER_P | T1 | OP | A1 | OP | B | – | MARK | B | MARK | OP |
| **OPQ** | FALLBACK | FALLBACK | FALLBACK | OP | FALLBACK | OP | FALLBACK | – | MARK | FALLBACK | MARK | OP |

Notes on the table:
- In OP, `mark` is **not** moved: it stays at the first opener after the period.
- "AS" is reached by period + one space (or period + close + space). "ASS" is
  reached by period + two or more spaces, or period + quote + space.
- These states were learned black-box: a Nerode-style table was built over all
  suffixes up to length 3 and minimised. The machine has 10 states. Its names and
  grouping are descriptive only.

### 3.3 What the table means in plain words

- **After `!` `?` `。` `！` `？`**:
  - any run of T, A, Q and C characters is absorbed, followed by whitespace;
  - the sentence ends before the first character that is not whitespace;
  - U+2029 is absorbed and ends the sentence after itself.
- **After a danda**: whitespace is absorbed, then a break comes before anything
  else. This includes a closing bracket and U+2029, so `a।\u2029b` →
  `[a।][\u2029][b]`.
- **After `.`** (class A):
  - **No space** after the period:
    - a letter or digit continues the sentence (`a.b c`, `3.14`, `U.S.A` stay
      one sentence);
    - after `."` or `.'`, a letter **breaks** (`a."b` → `[a."][b]`);
    - an opener or other character (O or D) right after the period starts a
      look-ahead (see "An opener run" below).
  - **One space**:
    - a lowercase letter continues the sentence (`e.g. this`);
    - an uppercase letter or other-letter (U) breaks (`Mr. Smith` → `[Mr. ][Smith]`);
    - a digit or close continues;
    - a quote, opener or other character starts the look-ahead.
  - **Two or more spaces**, or **quote + space**: a lowercase letter **breaks**
    too (`end.  next` → `[end.  ][next]`).
  - **An opener run** is a run of O, D or Q characters after a period. It is
    resolved by the first character after the run:
    - a letter (L or U) means a break **before the run** (`end. (Next)` →
      `[end. ][(Next)]`; `end. -next` → `[end. ][-next]`);
    - whitespace, a close or a digit means no break;
    - `!`/`?` turns it into a T sequence;
    - another `.` restarts the period logic.
  - **Fallback**: if the text ends inside an unresolved opener run, or (OPQ only)
    another character resolves it, the result is `FALLBACK`. That is the last
    accepted position, which is usually the position **before the period**, or
    `p+1`. This gives non-sentence-like splits such as `a. -` → `[a][.][ -]` and
    `Thanks. 😀` → `[Thanks][.][ 😀]` (see §4.3).
- `,` and digits after a period continue the sentence (`end. 1 Next` is one
  sentence).

---

## 4. Forward examples (UTF-16 offsets)

All of these come from `probes/sentence/s1_terminators.*`, `s2_abbrev.*` and
`s3_separators.*` and `s5_misc.*`. The model in §3 reproduces all 182 hand-probe lines in s1–s3 exactly.

### 4.1 Terminators

| input | B | segments |
|---|---|---|
| `A. B` | 0,3,4 | `[A. ][B]` |
| `A? B` / `A! B` | 0,3,4 | `[A? ][B]` |
| `A; B` / `A: B` / `A, B` | 0,4 | one |
| `A\u3002B` | 0,2,3 | `[A。][B]` |
| `\u4F60\u597D\u3002\u4F60\u597D\u3002` | 0,3,6 | two sentences |
| `\u4F60\u597D\uFF0E\u4F60\u597D` | 0,5 | one (`．` then a U letter, no space: no break) |
| `A\uFF0E B` | 0,3,4 | break |
| `A\uFF61 B` (halfwidth `｡`) | 0,4 | no break |
| `A\u061F B`, `A\u06D4 B`, `A\u2026 B`, `A\u203C B`, `A\u203D B`, `A\u2047 B`, `A\u0589 B`, `A\u1362 B`, `A\u104B B`, `A\u3001 B`, `A\U{11047} B` | 0,4 or 0,5 | no break |
| `A\u0964 B` | 0,3,4 | `[A। ][B]` |
| `\u0928\u092E\u0938\u094D\u0924\u0947\u0964\u0928\u092E\u0938\u094D\u0924\u0947` | 0,7,13 | danda breaks with no space |
| `A\U{1F600}. B` | 0,5,6 | `[A😀. ][B]` |
| `A.\U{1F600} B` | 0,6 | no break |
| `A..B C` | 0,6 | one |
| `A.. B` / `A... B` | 0,4,5 / 0,5,6 | break |
| `A?! B` / `A.? B` / `A?. B` | 0,4,5 | break |

### 4.2 Periods, abbreviations, continuation

| input | B | segments |
|---|---|---|
| `Mr. Smith went home.` | 0,4,20 | `[Mr. ][Smith went home.]` |
| `e.g. this is it.` | 0,16 | one |
| `U.S.A. is big.` | 0,14 | one |
| `The U.S.A. Is big.` | 0,11,18 | break |
| `Pi is 3.14 roughly. Yes.` | 0,20,24 | |
| `end.Next one` | 0,12 | one (no space) |
| `end. next one` | 0,13 | one |
| `end.  Next one` | 0,6,14 | |
| `end. 1 next` / `end. 1 Next` | 0,11 | one |
| `end. "Next"` / `end. (Next)` / `end. [Next]` / `end. 'next'` | 0,5,11 | break before opener/quote |
| `end. -next` / `end. _next` | 0,5,10 | break before `-` / `_` |
| `end. , next` / `end. ; next` | 0,11 | one (but see §6: `REV=[0,3,11]` for `; `) |
| `end. \u00E9t\u00E9` | 0,8 | one (lowercase) |
| `end. \u00C9t\u00E9`, `end. \u4F60\u597D`, `end. \u3042`, `end. \u05D0\u05D1`, `end. \u0E01\u0E02` | 0,5,… | break (U class) |
| `end. \u00BFQu\u00E9?` / `end. \u00A1Hola!` | 0,5,… | break before `¿` / `¡` |
| `end? next` / `end! next` | 0,5,9 | break even before lowercase |
| `end?next` | 0,4,8 | break without space |
| `end.\tNext` / `end.\u00A0Next` / `end.\u3000Next` | 0,5,9 | any S counts as space |
| `end.\u3000next` | 0,9 | one |
| `end.\t next` | 0,6,10 | two spaces then lowercase: break |
| `end.\u200BNext` / `end.\u00ADNext` | 0,9 | E is transparent: `.Next`, no break |
| `end.\u200B Next` | 0,6,10 | |
| `end. \u0301Next` / `end. \u2060Next` | 0,6,10 | E stays with the preceding sentence |
| `end\u0301. Next` | 0,6,10 | |
| `x. ;next` | 0,3,8 | `[x. ][;next]` (`;` is O, followed by a letter) |
| `He said "Stop." Then left.` | 0,16,26 | |
| `He said "Stop."Then left.` | 0,15,25 | break after `."` before a letter |
| `(Hi.) There` | 0,6,11 | |
| `Hi.) there` | 0,10 | one |
| `Hi?) there` | 0,5,10 | |
| `Hello.World` / `Hello?World` | 0,11 / 0,6,11 | |
| `etc.)  Next` | 0,7,11 | |
| `U.S.A. Next` / `U.S.A. next` | 0,7,11 / 0,11 | |
| `.\u0301 Def` | 0,3,6 | |
| `\u0301abc. Def` | 0,6,9 | E at text start is a body character |

### 4.3 Fallback quirks (forward)

| input | B | segments |
|---|---|---|
| `a. -` | 0,1,2,4 | `[a][.][ -]` |
| `a.\"- ` | – | `[a][.][\"- ]` |
| `end. \U{1F600}` | 0,3,4,7 | `[end][.][ 😀]` (emoji is O; the text ends inside the opener run) |

Mechanism, taking `Thanks. 😀` as the example:
1. The scan from 0 reaches the end of text in state OP. It returns `acc`, which is
   the position before `.`. That gives the segment `[Thanks]`.
2. The scan from the `.` reaches the end of text in OP with `acc` unset. It
   returns `p+1`. That gives the segment `[.]`.
3. The rest, ` 😀`, is one segment.

This pattern occurs whenever the text ends with `period, optional spaces or
quotes, then one or more O/D/Q characters`. Examples are an emoji, `-`, `*` or
`#` after a final period.

### 4.4 Separators, empty text and whitespace

| input | B | segments |
|---|---|---|
| `a\nb`, `a.\nb`, `a\n\nb`, `a\r\nb` (no period), `a\rb`, `a.\rb`, `a\u2028b`, `a.\u2028b`, `a\u000Cb`, `a.\u000Cb` | 0,n | one sentence |
| `a.\n\nb` | 0,4,5 | `[a.\n\n][b]` (two spaces + lowercase) |
| `a.\r\nb` | 0,4,5 | `[a.\r\n][b]` (same rule) |
| `a\u2029b` | 0,2,3 | `[a\u2029][b]` |
| `a.\u2029b` | 0,3,4 | |
| `a\u2029\u2029b` | 0,2,3,4 | each U+2029 ends a segment |
| `a\u2029\u0301b` | 0,3,4 | E after U+2029 joins it |
| `a\u0964)b` | 0,2,4 | `[a।][)b]`: danda then close breaks |
| `a\u0964\u2029b` | 0,2,3,4 | danda breaks before U+2029 |
| `a.\u0964b` | 0,2,3,4 | `[a.][।][b]` |
| `1.B` | 0,3 | one |
| `a\u0085b`, `a\u000Bb`, `a\u0000b` | 0,3 | one |
| `a.\u0085b` / `a.\u0000b` / `a.\u0000B` | 0,2,4 | `[a.][\u0085b]` (O then letter) |
| `` (empty) | 0 | none |
| `" "` / `"   "` / `\n` / `\n\n` | 0,n | one |
| `\u2029\u2029` | 0,1,2 | |
| `.` / `. ` / `?` / ` . ` | 0,n | one |
| `Hi. ` | 0,4 | trailing space kept |
| `Hi.   There.  ` | 0,6,14 | |
| `Hi!\n` / `Hi!\n\n` | 0,n | |
| `Hi! \n There` | 0,6,11 | `[Hi! \n ][There]` |

---

## 5. Supplementary characters, lone surrogates and U+FFFF

1. **Supplementary characters** are classified by code point (`classes.tsv` has
   supplementary ranges) and count as one unit in every rule. Boundaries never
   fall between the two halves of a pair in forward iteration or in
   `last()`/`previous()`.
2. **Lone surrogates** behave as class O, one unit each.
3. **Mid-surrogate offsets** passed to random-access methods: see §7.
4. **U+FFFF**:
   - Forward: whenever the scan reaches U+FFFF, the result is `acc` if set,
     otherwise `p+1`. A U+FFFF therefore always ends the segment in progress, at
     the last accepted position. If nothing was accepted (U+FFFF at segment
     start), U+FFFF is a one-unit segment of its own.
   - Examples:
     - `\uFFFF` → `[0,1]`;
     - `\u0020\uFFFF` → `[0,1,2]`;
     - `\u2029\uFFFF` → `[0,1,2]`;
     - `ab\uFFFFcd` → 0,2,3,5, i.e. `[ab][\uFFFF][cd]`.
   - Reverse: reading U+FFFF during the safe-point scan (§6.2) acts like reaching
     the start of the text, so the safe point becomes the text start.
   - Data: `probes/sentence/ffff.txt`, `random-access-ffff.txt`, `ops-ffff.txt`.

---

## 6. Random access: `following`, `preceding`, `isBoundary`, `previous`

### 6.1 Overview

- `next()` continues the forward scan (§3) from the **current** position.
- `following(i)` and `preceding(i)` do not use the forward boundary list. They
  first pick a start point:
  - if a cached value `K` is valid and `K < i`, the start point is `K`;
  - otherwise it is a **safe point** computed by scanning backwards (§6.2).

  They then run the forward scan from that start point, treating it as a segment
  start, and pick the answer from that segmentation.
- Because the start point need not be a true boundary, `preceding` and
  `previous` can return positions that are **not** forward boundaries. They are
  deterministic and fully described below.

Definitions:
- `fwd(s)` is the list `s, next(s), next(next(s)), …, n`, using the scan of §3
  started at `s`.
- `safe(x)` is defined in §6.2 below.

**Fresh iterator** (no cache, e.g. right after `setText`):
- `preceding(x)` for `0 < x ≤ n` = the largest element of `fwd(safe(x))` that is
  less than `x`.
- `following(i)` for `0 ≤ i < n` = the smallest element of `fwd(safe(i+1))` that
  is greater than `i`.
- `isBoundary(0)` = true.
- `isBoundary(i)` for i > 0 = `(following(i-1) == i)`.

These definitions are validated with 0 mismatches:
- every offset of 20,000 + 60,000 random class strings (`random-access.txt`);
- 20,000 strings with supplementary members (`random-access-supplementary.txt`,
  at UTF-16 offsets);
- 15,000 strings with U+FFFF;
- 60,000 strings over all 15 classes, including `o`, `n` and U+FFFF, with
  **uniformly random class members**. Every offset was checked, and so were the
  forward boundaries. `random-access-members.txt` holds the first 15,000.

### 6.2 Safe point: the reverse scan

`safe(x)` reads backwards from code point `x-1`, one code point at a time,
through the machine below. Starting state 0.

- **Start of text.** If the scan passes the start of the text, `safe(x) = 0`.
- **U+FFFF.** If it reads U+FFFF, `safe(x) = 0` (the scan stops as if it had hit
  the start).
- **Halt.** When the machine is in state **H** and reads any character at
  index `h`, it halts. Let `t = h+1` be the index of the character whose
  transition entered H:
  - `safe(x) = h + 2`, the position just after character `t`;
  - **unless** the character read immediately before it (at index `h+2`) was an
    E. In that case `safe(x) = h + 1`, the position just before character `t`.

Reverse transitions. Rows are states; columns are the class of the character
read.

| state | S | P | T | D | A | Q | C | E | L | N | U | O | **o** | **n** |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 1 | 1 | 1 | 2 | 1 | 1 | 1 | 3 | 4 | 4 | 5 | 2 | 5 | 5 |
| 1 | 1 | H | 1 | 2 | 1 | 1 | 1 | 1 | 4 | 4 | 5 | 2 | 5 | 5 |
| 2 | 7 | 1 | 8 | 2 | 8 | 2 | 9 | 2 | 4 | 4 | 5 | 2 | **2** | 5 |
| 3 | 1 | 1 | 1 | 2 | 1 | 1 | 1 | 3 | 4 | 4 | 5 | 2 | 5 | 5 |
| 4 | 10 | 1 | 8 | 2 | 1 | 4 | 11 | 4 | 4 | 4 | 5 | 2 | **4** | 5 |
| 5 | 1 | H | H | 2 | 1 | 1 | 1 | 5 | 4 | 4 | 5 | 2 | 5 | 5 |
| 7 | 7 | 1 | 8 | 2 | 8 | 9 | 9 | 7 | 4 | 4 | 5 | 2 | 5 | 5 |
| 8 | H | H | H | H | H | H | H | 8 | H | H | H | H | H | H |
| 9 | 1 | 1 | 8 | 2 | 8 | 9 | 9 | 9 | 4 | 4 | 5 | 2 | 5 | 5 |
| 10 | 10 | 1 | 8 | 2 | 1 | 11 | 11 | 10 | 4 | 4 | 5 | 2 | 5 | 5 |
| 11 | 1 | 1 | 8 | 2 | 1 | 11 | 11 | 11 | 4 | 4 | 5 | 2 | 5 | 5 |
| H | halt on whatever is read next | | | | | | | | | | | | | |

(State 6 of the learned machine is H.)

How the table was learned and validated:
- It is a black-box learned halting machine. The probe was a custom
  `CharacterIterator` that logs which indices the iterator reads through
  `setIndex`/`previous`.
- The halting index matches the JDK's lowest read index with 0 mismatches over
  the `reverse-halt.txt` corpus.
- The safe-point rule (`h+2` / `h+1`) is validated through the random-access
  results above.
- The `o` and `n` columns were fitted state by state, each to 40,000 halting
  observations (`reverse-halt-openers.txt` and `reverse-halt-comma.txt`; the
  first 10,000 lines are kept). For each state, the value given is the
  **unique** one with 0 mismatches.
- The complete model (forward §3 plus this table) was then checked with 0
  mismatches on two corpora:
  - fresh random access on 60,000 strings with uniformly random class members;
  - 30,000 stateful operation sequences on texts containing `(`, `,` and U+FFFF
    (`ops-openers-comma.txt`; first 10,000 kept).

#### 6.2.1 The two backward-only classes

- **`o` (Ps, Pi).**
  - In state 2 (entered by reading an O or D backwards), `o` acts like `O`: it
    stays in 2.
  - In state 4 (entered by reading a letter or digit), `o` acts like `L`: it
    stays in 4.
  - In every other state it acts like `U` and moves to state 5. From state 5, a
    `!`, `?` or U+2029 just before it stops the scan immediately.
  - The result is that `No. (1)`, `ca. (1)` and `No. (1` give `preceding(len)` =
    0, while `No. -10`, `ca. -10` and `Bo. -1)` give 2 (§6.3).
  - Treating `o` as `C` backwards is **not** equivalent: in state 2 the real
    successor is 2, while C would go to 9. On the 60,000-string member corpus,
    that variant mismatches 167 strings and treating `o` as plain `O`
    mismatches 5,296. The table above mismatches none.
- **`n` (`,` and the supplementary run-end marks).**
  - Read backwards, it behaves exactly like `U`.
  - Over 138,415 random strings it moved the safe point in 17,196 of 299,838
    calls, but it never changed a `preceding` or `following` result. Every moved
    safe point leads to the same answers.
  - An implementation may therefore treat `n` like `N` backwards with no
    observable difference in returned offsets. It is listed because the raw
    behaviour, how far the iterator reads backwards, does differ.

Example: `approx. $5` (classes L L L L L L A S O N), preceding(10).
1. The reverse scan reads:
   - `5` (N): state 0 → 4;
   - `$` (O): → 2;
   - space (S): → 7;
   - `.` (A): → 8;
   - `x` (L): → H;
   - then it reads `o` at h=4 and halts.
2. The character that entered H was `x` at index 5, and the character before it
   is not E. So `safe = 6`.
3. `fwd(6)` for `. $5` = {6, 10}.
4. So `preceding(10) = 6`, although the forward segmentation is `[0, 10]`.

### 6.3 Observed deviations (fresh iterator per call; `probes/sentence/s4_random_access.*`)

| text | forward B | `preceding` (x: result) | `REV` (last/previous) |
|---|---|---|---|
| `end. ; next` | 0,11 | 6..11: 3 | 0,3,11 |
| `approx. $5` | 0,10 | 9,10: 6 | 0,6,10 |
| `ca. -10` | 0,7 | 5..7: 2 | 0,2,7 |
| `No. (1)` | 0,7 | all 0 | equal |
| `Hi. (a)` | 0,4,7 | equal to forward | equal |
| `No. (a)` | 0,4,7 | 5..7: 4 | equal |
| `No. -10` / `ca. -10` / `Bo. -1)` | 0,7 | 5..7: 2 | 0,2,7 |
| `No. (1)` / `ca. (1)` / `No. (1` | 0,7 / 0,7 / 0,6 | all 0 | equal |

The `(` rows differ from the `-` rows only because `(` (class `o`) has a
different backward column from `-` (class `O`); see §6.2.1. These rows are model
predictions that match the coordinator's black-box observations of
`preceding(len)` and `probes/sentence/s4_random_access.out.txt`.

`following` and `isBoundary` matched the forward boundaries in these examples.
In general they need not: `following(i)` also starts from `safe(i+1)`. The
model above is the contract, not the forward list.

### 6.4 Stateful behaviour (cache `K`) — exact rules

The iterator holds `current` and a cache `K`. `setText` sets `current = begin`
and makes `K` invalid.

Notation:
- `begin`/`end` are the text bounds (0 and n for a String);
- IAE = `IllegalArgumentException`;
- DONE = -1.

| call | result | effect on `current` | effect on `K` |
|---|---|---|---|
| `first()` | begin | begin | unchanged |
| `last()` | end | end | unchanged |
| `current()` | current | – | – |
| `next()` | DONE if current ≥ end; otherwise forward scan (§3) from current | result (unchanged on DONE) | unchanged |
| `next(n)` | identical to calling `next()` n times (n>0), or `previous()` −n times (n<0), stopping at the first DONE; `next(0)` = current | as those calls | as those calls |
| `following(off)` | IAE if off < begin or off > end; DONE if off == end; else (see below) | end on DONE, else the result | `K = end` on DONE, else `K = result` |
| `preceding(off)` | IAE if out of range; DONE if off == begin; else (see below) | begin on DONE, else the result | unchanged on DONE, else `K = result` |
| `previous()` | DONE if current == begin; else `preceding(current)` | as preceding | as preceding |
| `isBoundary(off)` | IAE if out of range; `true` if off == begin; else `following(off-1) == off` | begin case: unchanged; else as `following(off-1)` | as `following(off-1)` |

How `following` and `preceding` compute their result:
- `following(off)`, off < end: start `s = K` if `K` is valid and `K < off`;
  otherwise `s = safe(off+1)`. The result is the smallest element of `fwd(s)`
  that is `> off`.
- `preceding(off)`, off > begin: start `s = K` if `K` is valid and `K < off`;
  otherwise `s = safe(off)`. The result is the largest element of `fwd(s)` that
  is `< off`.
- `isBoundary(off)` thus has the side effect of moving `current` to
  `following(off-1)`, whether it returns true or false.

Consequences:
- `previous()` chains from `last()` give exactly the iterated `preceding`
  results. This is the `REV` list.
- A fake boundary returned by `preceding` becomes `K` and seeds later calls.

Validation:
- 0 mismatches over 30,000 + 60,000 random operation sequences
  (`ops.txt`);
- 15,000 sequences on texts containing U+FFFF (`ops-ffff.txt`).

### 6.5 Text with a non-zero begin index

`setText(new StringCharacterIterator(s, begin, end, pos))` behaves exactly like
`setText(s.substring(begin, end))` with every offset shifted by `begin`.
- Characters outside `[begin, end)` are never seen.
- `first()` = begin and `last()` = end.
- Offsets below `begin` or above `end` raise IAE.
- `preceding(begin)` = DONE, and `following(end)` = DONE.

Verified on 390,393 calls with random prefixes and suffixes; see
`probes/begin-index.out.txt`.

---

## 7. Mid-surrogate offsets

A UTF-16 offset `u` that falls between the high and low surrogate of a
supplementary character at code-point index `li` behaves as follows:

- `preceding(u)` = `preceding(u+1)`, the call at the end of that code point.
  Verified on every mid offset of 37,793 strings.
- `following(u)` (fresh iterator, no usable `K`) is computed in four steps:
  1. Form a modified class string in which the supplementary character is
     replaced by **two O units** (high half, low half).
  2. Compute `s = safe(li+2)` on that modified string, i.e. the reverse scan
     starts right after the low half.
  3. If `s` is the mid position (`li+1` in the modified string), run the forward
     scan from `u`. Treat the lone low half as one O unit followed by the rest of
     the original text. The result is the first boundary `> u`.
  4. Otherwise (`s ≤ li`), run the forward scan on the original text from `s`.
     The result is the smallest boundary `> u`.

  In 99.9% of cases the result equals `following(start of that code point)`. Data:
  `probes/sentence/mid-surrogate.txt`; this rule matched all 68,094 mid offsets.
- With a valid cache `K < u` (e.g. after `preceding(u)` on the same iterator),
  `following(u)` is the smallest element of `fwd(K)` that is `> u`. Verified on
  8,979 mid offsets; see `mid-surrogate-after-preceding.txt`.
- `isBoundary(u)` for a mid offset is always false, since `following(u-1)` never
  returns a mid offset. Checked on 66,869 mid offsets in `random-access-supplementary.txt`. `current` moves as for `following(u-1)`.

These cases matter to callers that compute `offset - 1` next to a token that ends
with a supplementary character.

---

## 8. Differences from UAX #29 (Sentence Boundaries)

| Topic | UAX #29 | JDK ROOT sentence instance |
|---|---|---|
| Hard separators (SB4) | break after CR, LF, CRLF, U+0085, U+2028, U+2029 | only after U+2029 (+ trailing E). `\n`, `\r`, U+2028 and FF are spaces; U+0085 and VT are "other" |
| STerm set | ~150 code points (`! ? ‼ ‽ ⁇ ⁈ ⁉ ؟ ۔ ։ ። ။ ｡ …` incl. supplementary) | only `! ? 。 ！ ？` (+ danda with its own rule) |
| ATerm set | `.` U+2024 U+FE52 U+FF0E | `.` and U+FF0E only |
| Sp | white space except separators | includes `\t \n \f \r` and U+2028; excludes VT, U+0085 |
| Close | Ps, Pe, Pi, Pf, quotation marks | only Pe and Pf behave as closers; `"` and `'` have their own class; **Ps and Pi are "other"** in the forward scan; the backward scan gives them their own column (§6.2.1) |
| Lower (SB8) | Lowercase property (incl. `ª º`, modifier letters) | Ll only; Lt/Lm/Lo (and `ª º`) act like Upper |
| SB7 (`U.S.A`) | `Upper/Lower ATerm × Upper` only | any letter or digit directly after `.` continues: `1.B`, `中．中` do not break (UAX #29 breaks `1.B`) |
| SB8 (lowercase after ATerm) | never break if a Lower follows after Close* Sp* and non-letters | break if **two or more spaces** or quote+space precede the lowercase letter (`end.  next`). Break before an opener/other/quote run followed by any letter (`end. (see`, `end. 'next'`, `end. -next`, `x. ;next`) |
| SB8a (SContinue `, ; :` etc.) | no break | `,` continues (class N). `;` `:` continue only when followed by a space/close/digit (`end. ; next` one sentence; `x. ;next` breaks before `;`) |
| SB9–SB11 after STerm/danda | Close* Sp* ParaSep? stay with the sentence | after `!?`, T/A/Q/C runs and spaces are kept. After a **danda**, only spaces are kept: a following close bracket starts a new sentence |
| SB5 (Extend/Format) | ignored everywhere except after sot/separators | ignored everywhere except at the very start of a segment |
| End-of-text inside an opener run | not applicable | fallback splits: `a. -` → `[a][.][ -]`; `Thanks. 😀` → `[Thanks][.][ 😀]` |
| U+FFFF | ordinary (Cn, "Other") | forces a split at the last accepted position (or a 1-unit segment) |
| Unassigned supplementary ranges | Other | some are treated as uppercase letters (§2) |
| Supplementary Mn/Cf at run ends | Extend/Format | treated as numeric (§2) |
| Random access | defined only via forward segmentation | `preceding`/`previous`/`following` restart from a reverse-scan safe point or the cached `K` and can return positions that are not forward boundaries (§6) |

---

## 9. Open questions

1. **Exact class data provenance.** The JDK's Unicode data version was not
   determined. `Character` knows CJK Extension I (U+2EBF0) and Kirat Rai
   (U+16D40), so it is at least Unicode 16. The break rules appear to use their
   own range tables, as the run-end and unassigned-range anomalies in §2 show.
   `classes.tsv` was measured for every code point and is authoritative for this
   JDK build. A different JDK build may differ.
2. **Coverage limits of the learned machines.** The forward machine was validated
   on:
   - all class strings up to length 5 (12 letters, 271k strings);
   - 2.1M Nerode probes;
   - about 490k random strings up to length 25.

   The reverse machine was validated through random access over about 160k
   strings up to length 25, 60k of them with uniformly random class members. It
   was also checked against the exhaustive designed backward scan of every code
   point. A longer-range dependency that no test reached cannot be excluded, but
   none was ever observed.
   - Coverage caveat: the designed scan separates successor states by halting
     position and `preceding(len)`. Reverse states 0 and 3 are indistinguishable
     that way (their rows differ only in the E column, and both lead to 3 on E),
     so a code point whose backward column differs only between 0 and 3 would
     not show. Such a difference would also have no effect on results.
   - The "character before the one entering H was E" rule was not
     systematically probed per code point. It was only validated through the
     random-access corpora, where E is U+0301 or a random Mn/Me/Cf member.
3. **Mid-surrogate `following`** with a cached `K ≥ u`, or after mixed
   operations, was not separately tested. The §6.4 rules combined with §7 are
   the best prediction.
4. **Why Ps/Pi and the `n` set differ backwards** is unknown. It looks as if
   the backward rules were compiled from a different category grouping than the
   forward rules. The measured tables are what matter for the contract.
5. `getText()`, `clone()` independence and `setText(CharacterIterator)` where
   `pos ≠ begin` were not examined beyond what §6.5 states. `current` after
   `setText` was observed to be `begin`.

---

## 10. Probe files (`probes/`)

All outputs are raw JDK outputs, apart from CRLF → LF normalisation.

Probe tools (our own code, which only calls the public API) are in
`probes/tools/`, compiled with the bundled `javac`:
- `Probe.java`: hand probes. Modes `S`/`SF`; `SF` adds every offset for
  `following`/`preceding`/`isBoundary`.
- `Scan.java`: per-code-point scans.
- `Seq.java`: class strings; modes `enum`/`verify`/`rand`/`list`.
- `Learn.java`: forward state learning.
- `RA.java`: random access.
- `Ops.java`: operation sequences.
- `Spy.java`, `Halt.java`: the logging `CharacterIterator` for reverse reads.
- `RScan.java`: the per-code-point backward-sensitive scan (§2).
- `RAX.java`: fresh random access with uniformly random class members.
- `GcList.java`: lists code points by `Character.getType`.
- `Mid.java`, `Mid2.java`: mid-surrogate offsets.
- `Begin.java`, `Begin2.java`: non-zero begin index.
- `NextN.java`: `next(int)`.

Data files:

| file | content / format |
|---|---|
| `sentence/s1_terminators.{in,out}.txt`, `s2_abbrev.*`, `s3_separators.*`, `s4_random_access.*` | hand probes. `.out` lines: `input  len=n  B=[…]  [REV=[…]]  [segments]` |
| `sentence/classes.tsv` | class table (§2) |
| `sentence/scan.txt` | per-code-point scan signatures; the header lists templates (`X` = probed code point) |
| `sentence/enum5.txt` | **all** strings of length 1–5 over the 12 classes S P T D A Q C E L N U O. Line: `LETTERS b0,b1,…[ R r0,…]`. Boundaries are code-point indices into the letter string. Each letter is rendered by the representative in `classes.tsv` (S=U+0020, P=U+2029, T=`!`, D=U+0964, A=`.`, Q=`"`, C=`)`, E=U+0301, L=`a`, N=`1`, U=`B`, O=`-`, F=U+FFFF). ` R` gives the last()/previous() list when it differs |
| `sentence/ffff.txt` | same format; strings include F (U+FFFF); 20,000 lines |
| `sentence/random-access*.txt` | `LETTERS [OFFS=…] FB=[…] [REV=[…]] FOL=… PRE=… ISB=…`. FOL/PRE/ISB list the fresh-iterator result for every offset 0..len (ISB: T/F). `OFFS` (supplementary file) gives the UTF-16 offset of each letter; there, letters were randomly replaced by class members, preferring supplementary ones, and offsets are UTF-16 |
| `sentence/ops*.txt` | `LETTERS<TAB>op:arg=result/current …` executed in order on **one** iterator. Ops: `first last next prev(=previous) fol pre isb cur`. `arg` is ignored by ops without an offset. `EX` = IllegalArgumentException |
| `sentence/mid-surrogate.txt` | `LETTERS<TAB>supplementary letter indices<TAB>UTF-16 offset of each letter<TAB>following(u) for u=0..len<TAB>preceding(u)`, fresh iterator per call. Supplementary representatives: L=U+1D41A, U=U+1D400, N=U+1D7CE, E=U+1D167, O=U+1F600 |
| `sentence/mid-surrogate-after-preceding.txt` | same; `following(u)` was called right after `preceding(u)` on the same iterator |
| `sentence/reverse-halt.txt` | `LETTERS<TAB>preceding(len)<TAB>lowest index read backwards<TAB>1 if the backward read reached the start<TAB>positions s for which forward-from-s reproduces the JDK result` |
| `sentence/reverse-halt-openers.txt`, `reverse-halt-comma.txt` | same format, with class letters `o` (rep `(`) and `n` (rep `,`) |
| `sentence/reverse-scan-templates-designed.txt`, `reverse-scan-templates-random.txt` | `RScan` templates: class letters with one `X` at the position of the probed code point. Letter representatives as in `enum5.txt`, plus `o`=`(` and `n`=`,` |
| `sentence/reverse-scan-designed.txt`, `reverse-scan-random.txt` | `RScan` output. `SIG<TAB>id<TAB>…` lines give one `lowest-read/result` entry per template (`D` = reached start; positions are code-point indices). They are followed by `range<TAB>signature id` lines over all code points |
| `sentence/random-access-members.txt` | `LETTERS<TAB>code points<TAB>UTF-16 offset of each letter<TAB>forward boundaries<TAB>following(u) for u=0..len<TAB>preceding(u)`, fresh iterator per call. Each letter is a uniformly random member of its class in `classes.tsv` |
| `sentence/ops-openers-comma.txt` | operation sequences (format as `ops.txt`) on texts using `(` for `o`, `,` for `n` and U+FFFF for `F` |
| `sentence/s6_openers.{in,out}.txt` | hand probes for the `o` split, `SF` mode |
| `sentence/*.random-access.out.txt` | the s1, s2, s3 and s5 hand probes in `SF` mode: fresh `following`/`preceding`/`isBoundary` at every offset. The model reproduces all 213 hand-probe texts at every offset, including s4 and s6 |
| `begin-index.out.txt` | non-zero begin index probes |
