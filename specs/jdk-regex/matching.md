# JDK regular expressions as seen from Painless: matching semantics

Method: **clean-room, black-box**. The provenance, JDK version and notation are
the same as in `syntax.md`: no JDK source was read; marks are **(doc)** for the
Java SE 25 Javadoc and **(probed)** for the Elasticsearch 9.6.0 reference node
running OpenJDK 27.0.1.1.

Notation:
- `F[...]` lists every `find()` match as `start-end"text"(groups)`.
- `M[...]` is `matches()`; `L[...]` is `lookingAt()`.
- A group that did not take part is `_`.
- Offsets are UTF-16 code units.

---

## 1. Engine model

The observable behaviour is that of a **backtracking engine**:
- It tries alternatives left to right.
- Greedy quantifiers try more iterations first. Reluctant quantifiers try
  fewer first. Possessive quantifiers and atomic groups never give back what
  they matched.
- The first successful path wins. There is no POSIX longest-match rule.

Probed (p09_quant_groups):

| pattern | input | result |
|---|---|---|
| `/a\|ab/` | `ab` | F `0-1"a"`; M `0-2` (matches() backtracks into the second alternative) |
| `/ab\|a/` | `ab` | F `0-2"ab"` |
| `/(a\|ab)(c\|bcd)/` | `abcd` | `0-4`, groups `(0-1, 1-4)` |
| `/x(a\|ab)y/` | `xaby` | `0-4`, group `1-3` |
| `/<.*>/` | `<a><b>` | `0-6` |
| `/<.*?>/` | `<a><b>` | `0-3 3-6` |
| `/<.+?>/` | `<><b>` | `0-5` |
| `/a*+a/` | `aaa` | no match |
| `/(?:ab)*+ab/` | `ababab` | no match |
| `/a{0,1}+a/` | `a` | no match |
| `/(a+)++a/` | `aaa` | no match |
| `/(a\|ab)++c/` | `abc` | no match |
| `/(?>a\|ab)c/` | `abc` | no match |
| `/b\|a*/` | `aab` | `0-2 2-3 3-3` |
| `/\|a/` | `a` | `0-0 1-1`; M `0-1` |
| `/a\|/` | `ba` | `0-0 1-2 2-2` |

`matches()` and `lookingAt()` are searches anchored at the region start.
`matches()` additionally requires the match to end at the region end; it
backtracks until it finds such a path. Example: `/a*?/` M on `aaaa` → `0-4`,
while L → `0-0`.

The JDK avoids exponential blow-up for some nested quantifiers:
`/(a+)+b/` on 20 `a`s answers "no match" after about 2,500 reads, not 2^20. A
port is free to be faster. The read count only matters for the regex limit
(errors.md §5).

---

## 2. Capture semantics (probed: p09_quant_groups, p10_more, p14_misc)

Rules:
1. All groups are cleared at the start of every match attempt, so every
   `find()` starts clean:
   - `/(a|b)*/` on `abba` → `0-4(3-4)`, then `4-4(_)`;
   - `/(a)*/` on `aaa` → `0-3(2-3)`, then `3-3(_)`.
2. A repeated group holds its **last successful iteration**.
   `/(\w)+/` on `abc` → group `2-3`.
3. A group inside a repeated construct keeps its value from an earlier
   iteration when a later iteration does not enter it (doc and probed):
   - `/(a(b)?)+/` on `aba` → `(2-3, 1-2)`;
   - `/(?:a(b)?)*/` on `aba` → `(1-2)`;
   - `/(?:(a)|(b))+/` on `ab` → `(0-1, 1-2)`;
   - `/((a)|b)+/` on `ab` → `(1-2, 0-1)`.
4. A group set on a path that later backtracks away is reset to its value from
   before that path:
   - `/(a)?b|c/` on `ac` → `1-2"c"(_)`;
   - `/(a)|(b)/` on `ab` → `0-1(0-1,_)`, then `1-2(_,1-2)`.
5. **A greedy loop whose body can match empty performs one final empty
   iteration, which captures the empty string at the end**:
   - `/(a*)*/` on `aa` → `0-2(2-2)`;
   - `/(a*)+/` on `aa` → `0-2(2-2)`;
   - `/(a|)+b/` on `aab` → `(2-2)`;
   - `/(|a)+b/` on `aab` → `(2-2)`.

   But the reluctant `/(a|)*?b/` on `aab` → `(1-2)`, and `/(a?)+?b/` on `aab`
   → `(1-2)`.
6. Captures made inside a positive lookahead persist after it:
   `/(?=(a))a/` → `(0-1)`. A negative lookahead leaves its groups unset:
   `/(?!(a))b/` → `(_)`.
7. Captures inside a lookbehind persist. When the lookbehind has variable
   length, the **shortest** satisfying start is tried first:
   - `/(?<=(a+))b/` on `aab` → group `1-2`, not `0-2`;
   - `/(?<=(.*))b/` on `xyb` → `2-2`;
   - `/(?<=(a)*)b/` on `aab` → `_` (zero iterations suffice);
   - `/(?<=(a|aa))b/` and `/(?<=(aa|a))b/` on `aab` → both `1-2`.
8. Atomic groups and possessive quantifiers keep their captures:
   - `/(?>(a))b/` → `(0-1)`;
   - `/(a)++/` on `aaa` → `(2-3)`.
9. Back references see the current value of the group at the time they run
   (syntax.md §7.3):
   - `/(a)\1*/` on `aaa` → `0-3`;
   - `/(?:(a)b|x)*\1/` on `abxa` → `0-4(0-1)`.

---

## 3. Empty matches and how `find()` advances (probed: p09, p10_more, p18_surr)

- After a non-empty match ending at e, the next `find()` starts at e.
- **After an empty match at p, the next `find()` starts at p+1 (one UTF-16
  unit)**, and an empty match is then allowed there. Examples:
  - `/a*/` on `baaac` → `0-0 1-4 4-4 5-5`;
  - `/x*/` on `abcd` → `0-0 1-1 2-2 3-3 4-4`;
  - `/(?=a)|a/` on `aa` → `0-0 1-1`;
  - `/a|(?=b)/` on `ab` → `0-1 1-1`;
  - `/\b/` on `a b` → `0-0 1-1 2-2 3-3`.
- Because the bump is one UTF-16 unit, empty matches can occur **between the
  two halves of a surrogate pair**:
  - `/x*/` on `😀😀` → `0-0 1-1 2-2 3-3 4-4`;
  - `/(?:)/` on `😀a` → `0-0 1-1 2-2 3-3`;
  - `/\B/` on `😀` → `0-0 1-1 2-2`.
- A **failed** match attempt at position p moves the next attempt forward by
  one **code point**. It skips the low half of a valid pair:
  - `/\uDE00/` on `"😀 \uDE00"` → only `3-4`;
  - `/(?=\uDE00)/` on `😀` → nothing.

  If an earlier empty match lands inside a pair, the next attempt starts there.
  The engine then reads the lone low surrogate (§7):
  - `/\uDE00|x*/` on `😀` → `0-0 1-2"\uDE00" 2-2`;
  - `/x*|\uDE00/` on `😀` → `0-0 1-1 2-2`, because the empty alternative wins.
- When the input is exhausted, `find()` returns false. Later `find()` calls keep
  returning false until a reset (api.md §2).
- `/\b|x/` on `😀` → no match (there is no `\w` character).

---

## 4. Line terminators, `.`, `^`, `$`, `\A`, `\Z`, `\z` (probed: p08_anchors, p14_misc)

### 4.1 Line terminators

- By default the line terminators are `\n`, `\r\n` (one unit), `\r`, U+0085,
  U+2028 and U+2029.
- Under `(?d)` (UNIX_LINES), only `\n` is a terminator.
- `\u000B` and `\u000C` are **not** line terminators: `.` matches them. They are
  still in `\v` and `\R`.

### 4.2 `.`

- `.` matches one code point other than a line terminator. With `s` it matches
  every code point.
- `.` matches a whole surrogate pair as one unit (`/./` on `😀a` → `0-2 2-3`) and
  an unpaired surrogate as one unit.
- Under `(?d)`, `.` matches `\r` and U+0085 but not `\n`.

### 4.3 `^` and `$` without MULTILINE

- `^` matches only at offset 0. With a region, it matches at the region start
  when bounds are anchoring (api.md §6).
- `$` matches at the end of input. It also matches right before a **single
  final line terminator**, where `\r\n` counts as one terminator. Probed
  positions:

  | input | `$` matches at |
  |---|---|
  | `ab` | 2 |
  | `ab\n` | 2, 3 |
  | `ab\r\n` | 2, 4 (not 3) |
  | `ab\r` / `ab\u0085` / `ab\u2028` | 2, 3 |
  | `ab\n\n` | 3, 4 (not 2) |
  | `ab\n\r` | 3, 4 |
  | `ab\r\n\n` | 4, 5 |
  | `\n` | 0, 1 |
  | `\r\n` | 0, 2 |
  | empty | 0 |

- `\Z` gives the same positions as `$` without `m`. `\z` is the end of input
  only. `\A` is offset 0 (the region start with anchoring bounds).
- Under `(?d)`, only `\n` counts:
  - `$` on `ab\r\n` → 3, 4;
  - `$` on `ab\u0085` → 3 only;
  - `\Z` on `ab\r` → 3 only.
- `/a$\n/` does not match `a\nb`, because `$` there is not before the *final*
  terminator. `/a$\r\n/` matches `a\r\n`.

### 4.4 `^` and `$` with MULTILINE

- `^` matches at 0, and after every line terminator **unless that terminator
  ends the input**. It never matches between `\r` and `\n`.
- `$` matches before every line terminator and at the end of input. It never
  matches between `\r` and `\n`.

| input | `^`/m | `$`/m |
|---|---|---|
| `a\nb\r\nc\rd\u0085e\u2028f\u2029g\n` | 0 2 5 7 9 11 13 | 1 3 6 8 10 12 14 15 |
| `ab\n\n` | 0 3 | 2 3 4 |
| `\r\n` | 0 | 0 2 |
| `\r\n\r\n` | (not probed) | 0 2 4 |
| `a\r\nb` | 0 3 | 1 4 |
| empty | **no match** | 0 |

- **With `m`, `^` does not match the empty input** (`/^/m` on `""` → nothing),
  while `/^/` without `m` matches at 0.
- Under `(?d)` with `m`, only `\n` separates lines:
  - `^` on `a\r\nb` → 0, 3;
  - `$` on `a\r\nb\r\n` → 2, 5, 6;
  - `^` on `a\rb` → 0 only.

---

## 5. Case-insensitive matching (probed: p04_classes, p07_propmembers, p10_more, p17_case)

### 5.1 `i` without `u` (ASCII)

- Only ASCII letters fold: `a`–`z` ↔ `A`–`Z`. Non-ASCII characters match only
  themselves:
  - `é`/i does not match `É`;
  - `k`/i does not match U+212A;
  - U+212A/i matches only U+212A;
  - `I`/i matches `i` and `I` but not U+0130 or U+0131;
  - U+10400/i does not match U+10428.
- This applies to literals, `\Q…\E`, escapes (`\x41`/i matches `a`), classes and
  ranges, and back references.
- Property classes under `i` are widened (syntax.md §4.2), even without `u`.

### 5.2 `iu` (and `U`, which implies `u`)

Two code points match when they have the same **"lowercase of the uppercase"**.
Here uppercase and lowercase mean the simple, one-to-one Unicode mappings, as
`Character.toUpperCase(int)` and `Character.toLowerCase(int)`. This rule fits
every probe. Equivalence classes observed:

| class | members (hex) |
|---|---|
| k | `6B 4B 212A` |
| s | `73 53 17F` |
| ß | `DF 1E9E` |
| i | `69 49 130 131` (all four together) |
| σ | `3C3 3A3 3C2` |
| θ | `3B8 398 3D1 3F4` |
| ρ | `3C1 3A1 3F1` |
| ω | `3C9 3A9 2126` |
| ι | `3B9 399 345 1FBE` |
| å | `E5 C5 212B` |
| ǆ | `1C4 1C5 1C6` |
| µ | `B5 3BC 39C` |
| ṡ | `1E61 1E60 1E9B` |
| 𐐨 | `10428 10400` (supplementary works) |

- No multi-character folding:
  - `ss`/iu does not match `ß`;
  - `ß`/iu does not match `SS`;
  - `ﬀ`/iu matches only `ﬀ`, not `ff`;
  - U+0390 does not match U+1FD3.
- Compatibility forms are separate: `a`/iu does not match fullwidth `ａ` or `Ａ`.
- Classes, ranges and back references use the same rule under `iu`:
  - `[\u03b8]`/iu = the θ class;
  - `[\u03b8-\u03b8]`/iu = the θ class;
  - `[k-l]`/iu matches U+212A;
  - `[^k]`/iu does not match U+212A;
  - `(é)\1`/iu matches `éÉ`;
  - `(?<n>k)\k<n>`/iu matches `kK` with K = U+212A.

### 5.3 Inline case flags

`(?i)` and `(?iu)` behave like the literal flags within their scope
(syntax.md §9). `(?u)(?i)é` matches `É`; `(?i)é` does not.

---

## 6. Word boundaries `\b` / `\B` (probed: p08_anchors, p09_quant_groups)

`\b` holds at position p when exactly one of "the character before p is a word
character" and "the character at p is a word character" is true. Off-input
neighbours (before 0, at end) are non-word. Characters are read as code points.

**Without `U`:**
- A word character is `[a-zA-Z0-9_]`, the same as `\w`.
- In addition, a **non-spacing mark (gc=Mn) is a word character when the
  nearest preceding non-Mn character is a letter or digit** in the Unicode
  sense (`Character.isLetterOrDigit`), even if that base is not ASCII.
  Enclosing marks (Me) and spacing marks (Mc) never join.

| input | `\b` positions |
|---|---|
| `ab cd` | 0 2 3 5 |
| `é` | none |
| `éa` | 1 2 |
| `a\u0301b` | 0 3 (the mark joins `a`) |
| `a\u0301\u0301 b` | 0 3 4 5 |
| `1\u0301` | 0 2 |
| `_\u0301` | 0 1 (`_` is not a letter or digit, so the mark is non-word) |
| `é\u0301` | 1 2 (base `é` is a letter, so the mark is word while `é` itself is not) |
| `\u0301a` | 1 2 |
| `!\u0301a` | 2 3 |
| ` \u0301` | none |
| `a\u20DD` (Me) | 0 1 |
| `a\u0903b` (Mc) | 0 1 2 3 |
| `a\u200Db` (ZWJ) | 0 1 2 3 |
| `😀a` | 2 3 |
| `a𐐀` | 0 1 |
| `\u0660`, `\u2160`, `\u00AA`, `\u4E00` | none |
| empty | none; `\B` matches at 0 |

`/a\b/` on `aé` matches, because `é` is non-word. `/a\B\u0301/` matches
`a\u0301`.

**With `U`:**
- A word character is `\w` in its Unicode form (syntax.md §3), which already
  includes Mn, Mc and Me.

| input | `\b`/U positions |
|---|---|
| `é` | 0 1 |
| `a𐐀` | 0 3 |
| `\u0660` | 0 1 |
| `\u0301a` | 0 2 |
| ` \u0301` | 1 2 |

`/a\b/U` on `aé` does not match.

Open: the Mn-joining rule was derived from about ten samples. Not probed: a
mark after a supplementary letter, and an Mn mark following a joined mark that
follows a non-letter.

---

## 7. Surrogates and code points (probed: p03_escapes, p04_classes, p10_more, p18_surr)

- Matching works on **code points**:
  - a valid pair in the input is one character for `.`, classes, `\W`, `\D`,
    properties and literals;
  - `/../` does not match a lone `😀`;
  - `/\D+/` on `😀😀` → `0-4`.
- A pattern literal cannot match half of a valid input pair when the attempt
  starts at the pair's first unit:
  - `/\uD83D./`, `/.\uDE00/` and `/\uD83D/` do not match inside `😀`;
  - `/\uD83D/` on `\uD83D\uD83D\uDE00` → `0-1` only;
  - `/\uDE00/` on `\uDE00\uD83D\uDE00` → `0-1` only.
- Unpaired surrogates in the input are single code points. `.`, `[^x]`,
  `\p{Cs}` and `[\uD800-\uDFFF]` match them: `/.+/` on `a\uD800\uDE00b` matches
  the whole string, since the pair is valid.
- **An attempt that starts at the second unit of a pair sees a lone low
  surrogate.** Such a start comes from `find(int)`, a region start, or the
  empty-match bump of §3. Probed:
  - `find(1)` with `/\uDE00/` on `😀` → `1-2`;
  - `find(1)` with `/./` → `1-2`;
  - a region of (1,2) with `/./` → `1-2`;
  - `lookingAt` of `/\uDE00/` in region (1,2) → true.
- **A high surrogate at the region end is read together with its low half
  beyond the region, so it fails to fit.** In region (0,1) of `😀`, `/./` and
  `/\uD83D/` both find nothing.

---

## 8. Alternation inside quantifiers, and zero-width loops (probed: p09, p14_misc)

- A quantified zero-width construct is treated as optional or as one iteration
  (syntax.md §6.3). There is no infinite loop.
- `/(?:a|b|)+/` on `ab` → `0-2 2-2`.
- `/(a|)*?b/` on `aab` → group `1-2` (see §2 rule 5).

---

## 9. Lookaround (probed: p09, p10_more, p15_lb, p16_lb2)

Lookahead:
- `(?=X)` / `(?!X)` test X at the current position without consuming input.
- They may look past the end of the region only with transparent bounds
  (api.md §6).

Lookbehind:
- `(?<=X)` / `(?<!X)` succeed when some start s, with p − max ≤ s ≤ p − min,
  lets X match **exactly** from s to p. min and max are X's length bounds in
  UTF-16 units, as computed by the rules below. Starts are tried from p − min
  outwards, so the shortest match comes first (§2 rule 7).
- Examples:
  - `/(?<=a+)b/` on `aaab` → `3-4`;
  - `/(?<=^a*)b/` on `aab` → `2-3`;
  - `/(?<=a{1,3})b/` on `aaaab` → `4-5`;
  - `/(?<=ab|c)d/` on `abd cd bd` → `2-3 5-6`;
  - `/(?<!a+)b/` on `aab b` → `4-5`;
  - `/(?<=a)/` on `aaa` → `1-1 2-2 3-3`;
  - `/(?<=\b)a/` on ` a` → `1-2`;
  - `/(?<=(?:ab){1,3})c/` on `ababc` → `4-5`;
  - `/(?<=[a-z]{2,3})c/` on `xbc` → `2-3`;
  - `/(?<=(?>a)*)c/` on `aac` → `2-3`.
- **Length accounting quirk with supplementary characters.** The width of each
  element is counted in UTF-16 units as follows:
  - A supplementary character typed **directly** in the pattern counts as 2.
  - Every other single-character element counts as 1: an escape such as
    `\x{1F600}` or `\uD83D\uDE00`, a class, a property, `.`, `\X`.

  So with a supplementary character before the current position, these fail:
  - `(?<=\x{1F600})b`, `(?<=\uD83D\uDE00)b`, `(?<=[\x{1F600}])b`,
    `(?<=\p{So})b`, `(?<=\X)b` and `(?<=.{2})b` on `😀b` → no match;
  - `(?<=\X)c` on `e\u0301c` → no match.

  And these succeed:
  - `(?<=😀)b` (literal) → `2-3`;
  - `(?<=x😀)b` on `x😀b` → `3-4`;
  - `(?<=.)b` on `😀b` → `2-3`, because `.` at offset 1 reads the lone low
    surrogate;
  - `(?<=.{1,2})b` on `😀b` → `2-3`;
  - `(?<=\X*)c` on `e\u0301c` → `2-3` (zero width).

  `(?<=\uD83D)\uDE00` on `😀` does not match.
- Lookbehind always sees text before the region start when bounds are
  transparent, and never when they are opaque (api.md §6).

---

## 10. CANON_EQ (flag letter `c`) (probed: p13_canon)

- Canonical equivalence is applied to characters written **literally**
  (unescaped) in the pattern:
  - `/å/c` matches `a\u030A`;
  - `/[å]/c` matches `a\u030A`;
  - `/é/c` matches both `e\u0301` and `é`;
  - `/é+/c` matches `e\u0301ée\u0301` in one run;
  - `/ḍ̇/c` (U+1E0B U+0323) matches U+1E0D U+0307, so canonical reordering
    applies;
  - Hangul: `/각/c` matches the conjoining jamo `\u1100\u1161\u11A8`, and
    `/\u1100\u1161/c` (written literally) matches `가`.
- **Escaped characters are not normalised:**
  - `/a\u030A/c` (escape) does not match `å`;
  - `/e\u0301/c` matches only the decomposed form;
  - `/\u212b/c` (escaped ANGSTROM SIGN) matches neither `Å` nor `A\u030A`;
  - `/a\u0323\u0307/c` does not match its reordered form.
- `.` under `c` still matches single code points: `/./c` on `e\u0301` → `0-1 1-2`.
- With `ci`: `/é/ci` on `E\u0301 É` matched only `0-2`, not the precomposed
  `É`. The combination is unreliable; this is recorded as observed.
- `(?c)` inline has no matching effect (syntax.md §9).

Open: the full CANON_EQ behaviour (combining sequences inside classes,
quantifiers on decomposed sequences, interplay with `i`/`u`) is only sampled.
It is low priority; Painless scripts rarely use `c`.

---

## 11. Other observations

- `x{2147483647}` compiles. Matching it against short inputs simply fails.
- `/(?:x{0,2147483647})/` behaves like `x*`.
- `\G`:
  - It matches at the end of the previous match, or at the search start of the
    first `find()`:
    - `/\Ga/` on `aab` → `0-1 1-2`;
    - `/a|\G/` on `xa` → `0-0 1-2 2-2`;
    - `/\Ga|b/` on `aab` → `0-1 1-2 2-3`;
    - `/(?<=\G)a/` on `aa` → `0-1 1-2`.
  - After `find(int)`, `\G` is the given start: `/\Ga/` find(1) on `xaa` → `1`,
    then the next `find()` → `2`.
  - After `reset()` it is the region start.
- `\b{g}` positions:
  - `e\u0301x` → 0 2 3;
  - `\r\nab` → 0 2 3 4;
  - `🇺🇸🇫` → 0 4 6;
  - `👨‍👩` → 0 5;
  - empty input → 0.
