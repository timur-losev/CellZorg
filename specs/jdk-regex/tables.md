# JDK regular expressions as seen from Painless: Unicode character tables

Method: **clean-room, black-box**. No JDK source code was read (no `src.zip`, no
OpenJDK repository, no decompiled classes) and no Elasticsearch source code was
read. Every membership, mapping and name fact in this note and in
`probes/tables/` was **measured** on the reference node. Two public Unicode data
files (Unicode 17.0.0 `Blocks.txt` and `PropertyValueAliases.txt` from
unicode.org) were used **only as lists of candidate names** to try; none of
their range or property data was copied.

Reference node: Elasticsearch 9.6.0 (ES2, `127.0.0.1:9250`), JDK from
`GET /_nodes/jvm`: `27.0.1.1`, `OpenJDK 64-Bit Server VM`, `27.0.1.1+4-22`.
Only `POST /_scripts/painless/_execute` was used to probe.

Companion files: `syntax.md` §3–§4 (which properties exist and how names are
parsed), `matching.md` §5–§6 (case folding and word boundaries).

---

## 1. Unicode version (inference)

The JDK's data matches **Unicode 17.0**. This is an inference from the measured
tables and public Unicode facts, not a direct probe:
- `\p{IsAssigned}` has 299,382 members. That is Unicode 17.0's 159,801 graphic
  and format characters, plus 65 controls, 137,468 private-use code points and
  2,048 surrogates.
- `UnicodeScript` has the Unicode 17 scripts (`BERIA_ERFE`, `SIDETIC`, `TAI_YO`,
  `TOLONG_SIKI`, …), and `UnicodeBlock` has `CJK_UNIFIED_IDEOGRAPHS_EXTENSION_J`.

A port that uses these tables is pinned to this data. It must not take tables
from another Unicode version.

## 2. File format

All files are under `probes/tables/`, UTF-8 with LF line endings.
- The first line is a comment that starts with `#`. It says what the table is,
  how it was measured, and gives the JDK version. There are no other comment
  lines.
- **Range files** have one row per range: `lo<TAB>hi` or `lo<TAB>hi<TAB>value`.
  Code points are uppercase hex without `0x`. Rows are sorted, do not overlap,
  and are maximal: two adjacent rows never touch with the same value.
- **Mapping files** have one row per code point: `cp<TAB>mapped`. Only code
  points whose mapping differs from themselves are listed.
- **Name files** have one row per spelling: `CONSTANT<TAB>spelling`.

## 3. How the tables were measured

Painless facts that shaped the method (probed):
- `Character.getType`, `isMirrored`, `isWhitespace`, `isLowerCase`,
  `isJavaIdentifierStart` and the other `isXxx` predicates are reachable with an
  `int` argument. They accept supplementary code points.
- **`Character.toUpperCase`, `toLowerCase` and `toTitleCase` are reachable only
  through the `char` overload.** `Character.toUpperCase((int)0x10428)` fails to
  compile with "Cannot cast from [int] to [char]".
- `Character.UnicodeScript` (`of`, `forName`, `values`, `name`) and
  `Character.UnicodeBlock` (`of`, `forName`, `toString`) are reachable.
  `Character.isEmoji` is not.
- `StringBuilder.appendCodePoint` and `String.toUpperCase(Locale)` /
  `toLowerCase(Locale)` are reachable.

The code-point space was processed in chunks of 0x10000, with the chunk bounds
passed through `params`. Only a few distinct script sources were compiled; the
compilation rate limit was never hit. A full run of all drivers takes about 31
seconds (`probes/p30_run.txt`).

| driver (`probes/tools/`) | what it measures |
|---|---|
| `p30_gc_case.py` | `Character.getType(cp)` for every code point, run-length encoded. Also the case mappings (§3.2). |
| `p30_sets.py` | Regex membership tables (§3.1). Also all general-category classes `\p{Lu}` … `\p{Cn}`, `\p{L}` … `\p{C}`, `\p{LC}` and `\p{LD}`, kept in `probes/p30_gc_regex.json`. |
| `p30_gc_names.py` | Maps `getType` numbers to names (§4.1) and writes `general_category.tsv` and `gc_numbers.tsv`. |
| `p30_scripts.py` | `UnicodeScript.of` for every code point, a regex cross-check, and accepted names (§5). |
| `p30_blocks.py` | `UnicodeBlock.of` for every code point, a regex cross-check, and accepted names (§6). |
| `p30_api_sets.py` | `Character.isXxx(int)` against the regex tables, and relations between tables (§4.2). Output in `probes/p30_compare.txt`. |
| `p30_questions.py` | The small open questions (§8). Output in `probes/p30_questions.txt`. |
| `p30_verify.py` | Structural checks and spot checks (§7). Output in `probes/p30_verify.txt`. |
| `p30_all.py` | Runs everything in order and writes `probes/p30_run.txt`. Usage: `python -I p30_all.py <Blocks.txt> <PropertyValueAliases.txt>`. |
| `p30_lib.py` | Shared helpers: chunking, run merging, TSV I/O. |

### 3.1 Membership through the regex itself

For each chunk:
1. The script builds a string of every non-surrogate code point of the chunk,
   using `appendCodePoint`.
2. It runs a find-all of `/\p{X}+/` (or `/\w+/U` and similar) over that string.
3. Each match start and end is turned back into code points with
   `codePointAt` and `codePointBefore`.

Lone surrogates `D800`–`DFFF` are tested one at a time, each as a one-char
string, so a high and a low surrogate can never pair up. The regex read limit
(factor 6) was never reached.

### 3.2 Case mappings

- **BMP**: `(int)Character.toUpperCase((char)cp)` and the `toLowerCase`
  equivalent. These are the documented simple mappings; the `char` and `int`
  overloads are documented to agree on BMP code points.
- **Supplementary**: `String.toUpperCase(Locale.ROOT)` and
  `toLowerCase(Locale.ROOT)` of the one-code-point string. The `int` overload
  is not reachable from Painless, so the String route stands in for it.

Why the String route is trusted for supplementary code points:
- Over the BMP, the String route was compared with the `char` route for every
  code point. They differ at 103 code points, listed in
  `probes/p30_case_routes.txt`. At every one of them the String route gives
  **several** code points: a full or special mapping such as `ß`→`SS`, or
  `İ`→`i̇` for lowercasing. **They never disagree on a single code point.**
- On supplementary code points, the String route always gave exactly one code
  point.
- 40 sampled supplementary pairs were confirmed through the regex:
  `/\x{cp}/iu` matches the mapped code point.

## 4. General category and binary properties

### 4.1 `general_category.tsv` and `gc_numbers.tsv`

`Character.getType(int)` was measured for every code point. Each number was
then named by **equality of sets**: over 0..10FFFF, the code points with type
*n* are exactly the members of one two-letter regex class. The result:

| getType | gc | getType | gc | getType | gc |
|---|---|---|---|---|---|
| 0 | Cn | 11 | No | 22 | Pe |
| 1 | Lu | 12 | Zs | 23 | Pc |
| 2 | Ll | 13 | Zl | 24 | Po |
| 3 | Lt | 14 | Zp | 25 | Sm |
| 4 | Lm | 15 | Cc | 26 | Sc |
| 5 | Lo | 16 | Cf | 27 | Sk |
| 6 | Mn | 18 | Co | 28 | So |
| 7 | Me | 19 | Cs | 29 | Pi |
| 8 | Mc | 20 | Pd | 30 | Pf |
| 9 | Nd | 21 | Ps | | |
| 10 | Nl | | | | |

- Type 17 never occurs.
- Every two-letter regex class `\p{Lu}` … `\p{Cn}` equals its `getType` set over
  the whole range. Lone surrogates are `Cs`; unassigned code points are `Cn`.
- `\p{L}`, `\p{M}`, `\p{N}`, `\p{P}`, `\p{S}`, `\p{Z}` and `\p{C}` are exactly
  the unions of their subcategories.
- `\p{LC}` = Lu ∪ Ll ∪ Lt, and `\p{LD}` = L ∪ Nd.

### 4.2 Membership tables

`cps` is the number of member code points.

| file | regex measured | rows | cps |
|---|---|---|---|
| `is_alphabetic.tsv` | `\p{IsAlphabetic}` | 761 | 147421 |
| `is_lowercase.tsv` | `\p{IsLowercase}` | 677 | 2595 |
| `is_uppercase.tsv` | `\p{IsUppercase}` | 660 | 2006 |
| `is_ideographic.tsv` | `\p{IsIdeographic}` | 21 | 110943 |
| `is_white_space.tsv` | `\p{IsWhite_Space}` | 10 | 25 |
| `is_hex_digit.tsv` | `\p{IsHex_Digit}` | 76 | 794 |
| `is_join_control.tsv` | `\p{IsJoin_Control}` | 1 | 2 |
| `is_noncharacter_code_point.tsv` | `\p{IsNoncharacter_Code_Point}` | 18 | 66 |
| `is_emoji.tsv` | `\p{IsEmoji}` | 151 | 1438 |
| `is_emoji_presentation.tsv` | `\p{IsEmoji_Presentation}` | 81 | 1219 |
| `is_emoji_modifier.tsv` | `\p{IsEmoji_Modifier}` | 1 | 5 |
| `is_emoji_modifier_base.tsv` | `\p{IsEmoji_Modifier_Base}` | 40 | 134 |
| `is_emoji_component.tsv` | `\p{IsEmoji_Component}` | 10 | 146 |
| `is_extended_pictographic.tsv` | `\p{IsExtended_Pictographic}` | 156 | 2848 |
| `is_letter.tsv` | `\p{IsLetter}` | 684 | 145672 |
| `is_titlecase.tsv` | `\p{IsTitlecase}` | 10 | 31 |
| `is_punctuation.tsv` | `\p{IsPunctuation}` | 199 | 856 |
| `is_control.tsv` | `\p{IsControl}` | 2 | 65 |
| `is_digit.tsv` | `\p{IsDigit}` | 72 | 770 |
| `is_assigned.tsv` | `\p{IsAssigned}` | 735 | 299382 |
| `java_mirrored.tsv` | `\p{javaMirrored}` | 114 | 554 |
| `java_whitespace.tsv` | `\p{javaWhitespace}` | 8 | 25 |
| `java_identifier_ignorable.tsv` | `\p{javaIdentifierIgnorable}` | 24 | 226 |
| `java_java_identifier_start.tsv` | `\p{javaJavaIdentifierStart}` | 708 | 145985 |
| `java_java_identifier_part.tsv` | `\p{javaJavaIdentifierPart}` | 828 | 149511 |
| `java_unicode_identifier_start.tsv` | `\p{javaUnicodeIdentifierStart}` | 685 | 145917 |
| `java_unicode_identifier_part.tsv` | `\p{javaUnicodeIdentifierPart}` | 812 | 149465 |
| `java_lower_case.tsv` | `\p{javaLowerCase}` | 677 | 2595 |
| `java_upper_case.tsv` | `\p{javaUpperCase}` | 660 | 2006 |
| `java_title_case.tsv` | `\p{javaTitleCase}` | 10 | 31 |
| `java_letter.tsv` | `\p{javaLetter}` | 684 | 145672 |
| `java_digit.tsv` | `\p{javaDigit}` | 72 | 770 |
| `java_letter_or_digit.tsv` | `\p{javaLetterOrDigit}` | 736 | 146442 |
| `java_alphabetic.tsv` | `\p{javaAlphabetic}` | 761 | 147421 |
| `java_ideographic.tsv` | `\p{javaIdeographic}` | 21 | 110943 |
| `java_defined.tsv` | `\p{javaDefined}` | 735 | 299382 |
| `java_space_char.tsv` | `\p{javaSpaceChar}` | 8 | 19 |
| `java_iso_control.tsv` | `\p{javaISOControl}` | 2 | 65 |
| `u_w.tsv` | `\w` with `U` | 802 | 149366 |
| `u_d.tsv` | `\d` with `U` | 72 | 770 |
| `u_s.tsv` | `\s` with `U` | 10 | 25 |
| `u_posix_<name>.tsv` | `\p{Lower}` … `\p{Space}` with `U` (13 files) | see `probes/p30_run.txt` | |

The POSIX classes without `U` are ASCII-only (syntax.md §4.2), so they have no
table.

Cross-checks, all measured over 0..10FFFF (`probes/p30_compare.txt`):
- **Every `\p{javaXxx}` table equals `Character.isXxx(int)`** evaluated
  directly, for all 18 `java*` classes.
- **`\p{javaLowerCase}` = `\p{IsLowercase}`** and **`\p{javaUpperCase}` =
  `\p{IsUppercase}`**, exactly. `IsLowercase` ⊋ Ll and `IsUppercase` ⊋ Lu.
- These pairs are equal:
  - `javaAlphabetic` = `IsAlphabetic` = `Alpha`/U;
  - `javaIdeographic` = `IsIdeographic`;
  - `javaLetter` = `IsLetter` = gc L;
  - `javaDigit` = `IsDigit` = `\d`/U = `Digit`/U = gc Nd;
  - `javaTitleCase` = `IsTitlecase` = gc Lt;
  - `javaDefined` = `IsAssigned` = everything except Cn;
  - `IsControl` = `javaISOControl` = `Cntrl`/U = gc Cc;
  - `IsPunctuation` = `Punct`/U = gc P;
  - `javaSpaceChar` = gc Z;
  - `\s`/U = `Space`/U = `IsWhite_Space`;
  - `Lower`/U = `IsLowercase` and `Upper`/U = `IsUppercase`;
  - `javaLetterOrDigit` = L ∪ Nd.
- These derived forms hold exactly:
  - `\w`/U = Alphabetic ∪ Mn ∪ Me ∪ Mc ∪ Nd ∪ Pc ∪ Join_Control;
  - `Alnum`/U = Alphabetic ∪ Nd;
  - `Blank`/U = Zs ∪ {9};
  - `XDigit`/U = Nd ∪ Hex_Digit;
  - `Graph`/U = everything except (White_Space ∪ Cc ∪ Cs ∪ Cn);
  - `Print`/U = (`Graph`/U ∪ `Blank`/U) minus Cc;
  - `ASCII`/U = 0–7F.
- **`javaWhitespace` ≠ `IsWhite_Space`.** `javaWhitespace` is
  (Zs ∪ Zl ∪ Zp minus `A0 2007 202F`) ∪ `9–D` ∪ `1C–1F`. So it has `1C–1F`,
  which White_Space lacks, and lacks `85`, `A0`, `2007` and `202F`, which
  White_Space has.
- `javaIdentifierIgnorable` = `0–8` ∪ `E–1B` ∪ `7F–9F` ∪ Cf.
- `javaJavaIdentifierStart` = L ∪ Nl ∪ Sc ∪ Pc, exactly.
- `javaUnicodeIdentifierStart`, `javaJavaIdentifierPart` and
  `javaUnicodeIdentifierPart` were not reduced to a formula; use the tables.
- `IsEmoji_Presentation` ⊆ `IsEmoji`, and `IsEmoji_Modifier` ⊆
  `IsEmoji_Component`.

### 4.3 Case mappings: `to_upper.tsv` (1505 rows) and `to_lower.tsv` (1488 rows)

Each table has 307 supplementary rows. These are simple, one-to-one mappings.
Examples:
- `1C5`→`1C4` (upper) and `1C5`→`1C6` (lower);
- `130`→`69` (lower);
- `131`→`49` (upper);
- `DF` has no uppercase entry.

matching.md §5.2 defines case-insensitive `iu` matching as "same lowercase of
the uppercase". These two tables are the data for that rule.

## 5. Scripts: `scripts.tsv` (1717 rows) and `script_names.tsv` (342 rows)

- `scripts.tsv` holds `UnicodeScript.of(cp).name()` for every code point. It
  covers 0..10FFFF exactly once. Unassigned, private-use and surrogate code
  points are `UNKNOWN`.
- There are 175 `UnicodeScript` constants, and every one occurs in
  `scripts.tsv`.
- **For every constant, the regex `\p{Is<CONSTANT>}` has exactly the same
  members as `UnicodeScript.of`**, over the whole range (0 mismatches).

Accepted names, from `UnicodeScript.forName` on 1,354 candidates:
- Matching is case-insensitive in every case tried.
- A name is accepted only if it is one of:
  - the constant name, with its underscores (`OLD_ITALIC`, `Old_Italic`);
  - the 4-letter ISO 15924 code from PropertyValueAliases (`Ital`, `Latn`,
    `Zyyy`, `Zinh`, `Zzzz`, …).
- Rejected:
  - spaces, hyphens or removed underscores (`Old Italic`, `Old-Italic`,
    `OldItalic`, `PhagsPa`);
  - `Hrkt` and `Katakana_Or_Hiragana`, which have no constant;
  - the extra aliases `Qaac` and `Qaai`.
- Regex compile checks on 51 spellings agree with `forName` in every case
  (`probes/p30_scripts.txt`). So `\p{Is<name>}` accepts a script name exactly
  when `forName` does. syntax.md §4.1 covers `script=` and `sc=`.

## 6. Blocks: `blocks.tsv` (346 rows) and `block_names.tsv` (804 rows)

- `blocks.tsv` holds `UnicodeBlock.of(cp).toString()`. Code points where
  `of()` returns null (no block) are omitted. Each of the 346 blocks is a single
  contiguous range, and 303,808 code points are covered.
- **For every block, the regex `\p{In<CONSTANT>}` has exactly the same members
  as `UnicodeBlock.of`** (0 mismatches).

Accepted names, from `UnicodeBlock.forName` on 3,742 candidates:
- Matching is case-insensitive.
- A name is accepted if it is one of:
  - the constant identifier (`GREEK`, `LATIN_1_SUPPLEMENT`,
    `CYRILLIC_SUPPLEMENTARY`);
  - the Unicode block name exactly as in Blocks.txt, with spaces and hyphens
    (`Greek and Coptic`, `Latin-1 Supplement`, `Arabic Extended-A`);
  - that name with only the spaces removed (`GreekandCoptic`,
    `Latin-1Supplement`, `ArabicExtended-A`).
- **Legacy names** are accepted for two blocks:
  - `Cyrillic Supplementary` and `CyrillicSupplementary`, for
    `CYRILLIC_SUPPLEMENTARY`, whose current name `Cyrillic Supplement` is also
    accepted;
  - `Combining Marks for Symbols` and `CombiningMarksforSymbols`, for
    `COMBINING_MARKS_FOR_SYMBOLS`.
- Rejected:
  - underscores or hyphens in place of spaces (`Greek_and_Coptic`,
    `Basic-Latin`);
  - an underscore form of the Unicode name that is not the constant
    (`GREEK_AND_COPTIC`, `CYRILLIC_SUPPLEMENT`);
  - PropertyValueAliases short names (`ASCII`, `Latin_1_Sup`, `Cyrillic_Sup`,
    `Misc_Symbols`, `CJK_Ext_J`).
  - Note: `Basic_Latin` is accepted only because it equals the constant
    `BASIC_LATIN` case-insensitively.
- One more constant is accepted, **`SURROGATES_AREA`** (only in that
  spelling). `\p{InSurrogates_Area}` compiles but **matches nothing**: not lone
  surrogates, not supplementary code points.
- Regex compile checks on 46 spellings agree with `forName`
  (`probes/p30_blocks.txt`).
- Limit: only the candidate spellings listed above were tried. A spelling
  outside that list could, in principle, also be accepted.

## 7. Verification (`probes/p30_verify.txt`)

Structural checks:
- Every range file is sorted, non-overlapping and maximal.
- `general_category.tsv` and `scripts.tsv` each cover 0..10FFFF exactly once
  (1,114,112 code points).
- Both mapping files are sorted and unique, with no identity rows.

Spot checks:
- Every table was re-probed with **fresh scripts, one code point per string**.
  The sample for each table has about 55–110 code points: seeded-random points,
  the ends of random rows and their neighbours, and `0 D800 DBFF DC00 DFFF
  10FFFF`.
- Membership tables were re-probed with the single-character regex.
- `general_category.tsv` was re-probed with `getType` and with all 30 regex gc
  classes.
- `scripts.tsv` and `blocks.tsv` were re-probed with `of()`, and with
  `\p{Is<script>}` and `\p{In<block>}` for 60 code points each.
- The case tables were re-probed through both routes for 90 code points, and
  with `/\x{cp}/iu` for 40 supplementary pairs.
- **Total: 5,835 checks, 0 mismatches.**

A second full run of all drivers reproduced every range and mapping table byte
for byte.

## 8. Open questions answered (`probes/p30_questions.txt`)

### a. `\p{IsDigit}`

`\p{IsDigit}` is the Unicode **Digit** property, which equals gc Nd. It is not
the POSIX class, and the `U` flag does not change it:
- `/\p{IsDigit}/` matches `5 660 6F0 FF15 1D7CE` but not `B2 BD 2160 2460`, both
  with and without `U`.
- `\p{Digit}` is POSIX: without `U` it matches only `5`; with `U` it is Nd.
- Over the full range, `IsDigit` = Nd (§4.2).

### b. Turning `U` off inline

`flags()` results:
- `/(?U-U)a/` → 0; `/(?U)(?-U)a/` → 0; `/(?-U)a/U` → 0;
- `/(?-u)a/U` → **256**; `/(?U)(?-u)a/` → 256.

Rules that follow:
- **`(?-U)` clears both UNICODE_CHARACTER_CLASS and UNICODE_CASE**, even when
  `u` was set separately: `/(?U)(?-U)a/u` → 0, `/(?-U)a/uU` → 0,
  `/(?u)(?U)(?-U)a/` → 0.
- `(?u)` after it sets `u` again: `/(?U)(?-U)(?u)a/` → 64.
- `(?-u)` clears only `u`, which leaves 256 (`U` without `u`). In that state:
  - `\w` stays Unicode: `/(?-u)\w/U` matches `é`;
  - case-insensitivity becomes ASCII-only: `/(?-u)\u00E9/iU` does not match
    `É`.
- `/(?U)(?-U)\w/` does **not** match `é` (`E9`), `É` or `660`; it matches only
  `a`. `(?U)(?-U)\p{Alpha}` and `(?U)(?-U)\b\w` are ASCII too.

### c. Case-insensitive `\w` and POSIX classes

Tested on `212A A a K k 17F S s C9 E9 2160 2170 24B6 1C5`:
- `/\w/iu`, `/\w/i`, `/\p{Alpha}/iu` and `/\p{Alpha}/i` match only `A a K k S s`.
  **`i`/`iu` does not widen `\w` or the non-`U` POSIX classes to case variants**:
  U+212A (Kelvin) and U+017F (long s) do not match.
- `/\w/U`, `/\w/iU` and `/\p{Alpha}/iU` match all 14.
- **`/\p{Lower}/iU` and `/\p{Upper}/iU` match all 14**, including `2160`,
  `2170`, `24B6` and the titlecase `1C5`. They widen to cased letters, as
  `\p{IsLowercase}`/i does (syntax.md §4.2).
- Without `i`: `/\p{Lower}/U` matches `61 6B 17F 73 E9 2170`, and
  `/\p{Upper}/U` matches `212A 41 4B 53 C9 2160 24B6`.
- `/\p{Lower}/iu` and `/\p{Upper}/iu`, without `U`, match ASCII letters only.
- Ranges under `iu` (a side observation):
  - `/[a-z]/iu` matches `212A` and `17F`;
  - `/[A-Z]/iu` matches `17F` but **not** `212A`.
  - This fits the rule "c, toUpperCase(c) or toLowerCase(toUpperCase(c)) is in
    the range" for every sample. It was not probed further.

### d. `\p{javaTitleCase}` under `i`

- `/\p{javaTitleCase}/i` (and `/iu`) matches all of
  `a A 1C5 1C4 1C6 2160 2170 24B6 2B0 AA 1F88`, the same as
  `/\p{IsTitlecase}/i`.
- `/\p{Lt}/i` is narrower: it matches `a A 1C5 1C4 1C6 1F88` but not
  `2160 2170 24B6 2B0 AA`.
- `/\P{javaTitleCase}/i` matches none of them.
- Without `i`, `\p{javaTitleCase}` matches `1C5 1F88` only.

### e. COMMENTS mode between a quantifier and its suffix

- **Whitespace between a quantifier and its `?` or `+` suffix is skipped**:
  - `/a* ?/x` on `aaa` gives empty finds at 0, 1, 2 and 3, the same as `/a*?/`;
  - `/a* +/x` is possessive: on `aaa` it finds `0-3` and then `3-3`.
- `/a{1} {2}/x` compiles and behaves like `/a{1}{2}/`: the second counted
  quantifier is ignored (syntax.md §6.2). On `aa` it finds `0-1 1-2`, and
  `matches()` is false.
- `/a* * /x` fails with "Dangling meta character '*'" at index 4.
- Inside braces (this confirms syntax.md §6.4):
  - `a{ 2}` and `a { 2 }` are "Illegal repetition" at index 2 and 3;
  - `a{2 }` and `a{2, 3}` compile;
  - `a {2}` compiles.

### f. Errors

The text is the PatternSyntaxException description and index. On the node the
message lines are separated by `\r\n`.

| pattern | result |
|---|---|
| `(?i` | `Unknown inline modifier` near index 3; the pattern line follows, with no caret line |
| `(?i-` | `Unknown inline modifier` near index 4 (no caret line) |
| `(?i)(?` | `Unknown inline modifier` near index 6 (no caret line) |
| `\B{x}` | `Illegal repetition` near index 3 |
| `\b{x}` | `Illegal repetition` near index 3 |
| `\b{g}` | **compiles** (grapheme-cluster boundary) |
| `\B{g}` | `Illegal repetition` near index 3 |
| `\p{IsAll}` | `Unknown character property name {IsAll}` near index 8 |
| `\p{IsLC}`, `\p{IsLD}` | compile |
| `\p{gc=LD}`, `\p{gc=LC}`, `\p{gc=L}` | compile |
| `[&&&&]` | `Bad class syntax` near index 2 |
| `[&&]` | `Bad class syntax` near index 2 |
| `[a-[b]]` | compiles. It matches `a`, `b` and `-`, but not `[` or `]`: the union of `a`, a literal `-` and the nested class `[b]` |
| `[a-&&b]` | `Illegal character range` near index 3 |
| `[a-&]` | `Illegal character range` near index 3 |
| `[a&&&b]` | compiles; matches `a` and `&` |
| `[&&a]`, `[a&&]` | compile; match `a` |

### g. Which digit names are accepted

- Accepted: `\p{IsDigit}`, `\p{Digit}`, `\p{IsNd}`, `\p{Nd}`, `\p{gc=Nd}`.
  `\p{Isdigit}` and `\p{IsDIGIT}` are also accepted, because binary property
  names are case-insensitive.
- Rejected with "Unknown character property name": `\p{isDigit}` (lowercase
  `is`), `\p{IsDecimal_Number}` and `\p{IsPosixDigit}`.

## 9. Case-insensitive membership rules (p31)

Raw matrix: `probes/p31_case_rule.txt`. Driver: `probes/tools/p31_case_rule.py`
(about 2 minutes against ES2; `--cached` reuses a scratch cache). Every rule
below was checked against every measurement in that file. §6 of the file
scores each rule (0 means no disagreement).

Notation: hex code points. U(c) and L(c) are the simple mappings from
`tables/to_upper.tsv` and `tables/to_lower.tsv` (identity where absent). The
**class** of c is K(c) = { x : L(U(x)) = L(U(c)) }.

### 9.1 What was measured

- **Matrix.** It covers the 12 equivalence classes {6B 4B 212A}, {73 53 17F},
  {69 49 130 131}, {3C3 3A3 3C2}, {3B8 398 3D1 3F4}, {3B9 399 345 1FBE},
  {E5 C5 212B}, {1C4 1C5 1C6}, {B5 3BC 39C}, {1E61 1E60 1E9B}, {10428 10400}
  and {DF 1E9E}. Each of the 37 members m appears as `\x{m}`, `[\x{m}]`,
  `[\x{m}-\x{m}]` and `[^\x{m}]`. The 15 requested ranges and 57 more are
  probed, 10 of them also negated. Back references are tested as `(.)\1` on
  c1 c2 (c1 = each member, c2 = each of the 2990 code points that have a
  simple mapping or are an image of one) and as `(\x{m})\1` on member pairs.
  The flags are `iu`, `iU`, `i` and `U`. Every pattern is run as a find-all
  over all code points 0..10FFFF.
- **Broad `iu`.** 3050 code points p are probed as `\x{p}`, `[\x{p}]`,
  `[p-p]` and `[p-(p+1)]`, each over 3184 inputs. The candidates are every
  code point with a simple mapping or titlecase, plus every code point that
  Python's `unicodedata` (Unicode 14) gives a non-trivial `casefold()` or a
  singleton canonical decomposition. Python was used **only to choose probe
  inputs** and to model the rejected folding candidates; no measured fact
  comes from it.
- **Blocks.** All 504 ranges `[lo-(lo+FF)]` of planes 0 and 1 run over every
  code point of planes 0 and 1.
- **Back references.** `(.)\1` runs on 6150 candidate pairs.
- **Classes with several items.** 17 classes mix members, ranges, nesting,
  `&&` and `[^…]`.
- **Titlecase.** `Character.toTitleCase(char)` was measured over the BMP. It
  differs from `toUpperCase` only for 1C4–1CC and 1F1–1F3 (the digraphs) and
  for Georgian 10D0–10FA and 10FD–10FF (title = itself). No rule below needs it.

### 9.2 Literal, one-member class, back reference (`iu`, `iU`)

    c matches p  ⇔  L(U(c)) = L(U(p))          (i.e. c ∈ K(p))

- `\x{p}` and `[\x{p}]` give the same set for all 3050 probed p.
- A back reference compares the input char with the captured **text**, not
  with the pattern: `(\x{6B})\1` matches `212A 4B`.
- The same partition comes from U(L(c)) = U(L(p)): with the measured tables
  the two give the same classes for every cased code point. The rule involves
  no titlecase and no folding to several characters.
- Members of a multi-item class are united (`[\x{4B}a]` = K(4B) ∪ K(61)).
- `[^…]` is the exact complement of the positive class over 0..10FFFF.

### 9.3 Ranges (`iu`, `iU`)

A range is the union of its single code points:

    c matches [lo-hi]  ⇔  ∃ x ∈ [lo, hi] :
          x = c  ∨  x = L(c)  ∨  U(L(x)) = U(c)  ∨  (x, c) ∈ FOLD_EXTRA
    FOLD_EXTRA = { (1FD3, 390), (1FE3, 3B0), (FB05, FB06), (3D1, 3F4) }

Here is the same rule stated per input code point. It was checked to be
identical over 3184 × 3184 (c, x) pairs.

- **Irregular uppercase.** These are the code points with
  U(L(c)) ≠ U(c): exactly **130, 3F4, 1E9E, 2126, 212A, 212B**. Such a c
  matches a range only if c or L(c) lies in it. 3F4 also matches when 3D1
  lies in it.
- **Every other c** matches if the range contains any member of K(c).
- **FOLD_EXTRA in one direction.** 390 also matches when 1FD3 is in the
  range, 3B0 when 1FE3 is, and FB06 when FB05 is. The reverse never holds:
  `[\x{390}-\x{390}]` does not match 1FD3. A literal or `[p]` never uses
  these pairs: `\x{1FD3}` matches only 1FD3.

Consequences:
- ASCII and non-ASCII ranges follow one rule. No ASCII special case is
  needed.
- `[A-Z]` = A–Z a–z 131 17F. 212A and 130 are irregular, and neither they
  nor their lowercase are in A–Z.
- `[a-z]` adds 130 and 212A, because L(130) = 69 and L(212A) = 6B.
- `[\u212a-\u212b]` matches k, K, å and Å, because 212A ∈ K(6B) and
  212B ∈ K(E5). `[k]` matches 212A by §9.2.
- `[p-p]` is not `[p]`:
  - `[49-49]`, `[4B-4B]`, `[C5-C5]`, `[131-131]`, `[398-398]` and
    `[3A9-3A9]` lack 130, 212A, 212B, 130, 3F4 and 2126 respectively;
  - `[1FD3-1FD3]`, `[1FE3-1FE3]` and `[FB05-FB05]` add 390, 3B0 and FB06.
- Nesting, union and `&&` combine these sets as sets:
  - `[[K-K]]` = {4B 6B};
  - `[K-K\x{4B}]` = {4B 6B 212A};
  - `[K-K&&\x{212A}]` = {4B 6B}.
- `[^lo-hi]` is the exact complement.

FOLD_EXTRA cannot be derived from toUpperCase/toLowerCase. It is a fixed
four-entry table, measured on Unicode 17 data:
- 1FD3, 1FE3 and FB05 have no simple mapping at all.
- 3D1 → 3F4 has a structural twin, 131 → 130, that does **not** match:
  `[\x{131}-\x{131}]` does not match 130, but `[\x{3D1}-\x{3D1}]` matches 3F4.
  No rule built only from U and L separates the two.

The four pairs are exactly what the following term adds:
"c = A(x) or L(c) = A(x)", with A(x) the Unicode simple case folding (C+S) of
x where it differs from L(x). Every other pair that this term produces is
already covered by the other terms. This reading is the only explanation
found; the table is the normative form.

### 9.4 Flag `i` without `u`, flag `U` without `i`

- **`i`:** only the ASCII letters fold, in all four forms. c matches p when
  c = p, or when both are ASCII letters that differ only in case. c matches a
  range when c, or its ASCII case partner, is in the range.
  - `[A-Z]/i` = A–Z a–z;
  - `[\x{100}-\x{17F}]/i` = just the range;
  - `\x{212A}/i` = {212A};
  - `(.)\1/i` folds only ASCII.
- **`U` alone** implies UNICODE_CASE but not CASE_INSENSITIVE, so nothing
  folds:
  - `/\x{6B}/U` = {6B};
  - `[A-Z]/U` = A–Z;
  - `(.)\1/U` matches identical pairs only.
- **`iU` equals `iu`** for every probed pattern, negation and back reference.

### 9.5 Rejected candidates (first counterexamples)

Literal, `[p]` and back reference:

| candidate | counterexample |
|---|---|
| c=p ∨ U(c)=U(p) ∨ L(c)=L(p) | `\x{130}` matches 131, and `\x{3D1}` matches 3F4 |
| c=p ∨ U(c)=U(p) | `\x{6B}` matches 212A |
| c=p ∨ L(c)=L(p) | `\x{73}` matches 17F |
| c=p ∨ U(c)=p ∨ L(c)=p | `\x{4B}` matches 212A |
| simple case folding S(c)=S(p) | `\x{69}` matches 130 and 131. 390 and 1FD3 do not match each other |

Ranges:

| candidate | counterexample |
|---|---|
| in(c) ∨ in(U(c)) ∨ in(L(c)) | `[a-z]` matches 131 and 17F. `[\u212a-\u212b]` matches k |
| … ∨ in(L(U(c))) | `[\u2129-\u212b]` matches 4B 6B C5 E5. `[\u0130-\u0131]` matches 49 69. `[\u0100-\u017f]` matches 49 53 69 73 |
| … ∨ in(U(L(c))) ∨ in(T(c)) | predicts `[K-K]` ∋ 212A and `[A-Z]` ∋ 130; neither is observed. Still misses k ∈ `[\u212a-\u212b]` |
| range meets K(c) (range = union of literals) | predicts `[A-Z]` ∋ 130, 212A and `[K-K]` ∋ 212A. Misses 390 and 3B0 ∈ `[\u1f00-\u1fff]` |
| case-folding closure S(x)=S(c) | `[A-Z]` matches 131; predicts `[K-K]` ∋ 212A |
| final rule without FOLD_EXTRA | `[\u1f00-\u1fff]` matches 390 and 3B0. `[\u03d1-\u03d1]` matches 3F4 |
| `[p]` and `[p-p]` treated alike | see the `[p-p]` list in §9.3 |

### 9.6 Limits

- The probe inputs were all code points that have a simple mapping, a
  titlecase, a Python (Unicode 14) casefold, or a singleton decomposition.
  The block scan also tests every range start in planes 0–1 against inputs in
  other blocks. Two kinds of pair remain unprobed:
  - a pair of code points in the **same** 0x100 block;
  - a pair where neither code point is in the input set, for example a fold
    first added after Unicode 14 to a code point that has no simple mapping.
- Classes that mix several items were checked only on the 17 patterns of
  `p31_case_rule.txt` §4b.
- Canonical equivalence (`c`/CANON_EQ) together with `iu` was not probed.

## 9a. Canonical decompositions (`nfd.tsv`, p32)

`probes/tools/p32_nfd.py` measured `Normalizer.normalize(s, Form.NFD)` for
every code point `s` that `Normalizer.isNormalized(s, Form.NFD)` rejects:
2,081 code points, one row each (`cp<TAB>decomposition`). The 11,172 Hangul
syllables AC00..D7A3 also decompose; they are left out of the table, and the
driver checked that none of their jamo is of category Mn. Only the
CANON_EQ complexity check (errors.md §2.8) reads the table; the generator
keeps the category Mn pattern of each decomposition where it differs from the
code point's own category.

## 10. Not measured, and limits

- `Character.toUpperCase(int)` and `toLowerCase(int)` cannot be called from
  Painless. Supplementary mappings come from the String route; §3.2 gives the
  evidence for it.
- Titlecase mappings (`toTitleCase`) were not tabulated as a table file. The
  BMP differences from `toUpperCase` are listed in `probes/p31_case_rule.txt`
  §0. No regex construct needs them (§9).
- Block and script name acceptance was measured only on the candidate lists
  (§5, §6). A spelling outside those lists cannot be ruled in or out.
- Emoji properties could be measured only through the regex, because
  `Character.isEmoji` and the related methods are not reachable from Painless.
- `\X` and `\b{g}` segmentation (UAX #29) depends on further properties
  (Grapheme_Cluster_Break, InCB) that no regex class exposes. Those were not
  tabulated.
