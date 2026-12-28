# `java.net.IDN`: `toUnicode` and `toASCII` with flag 0

Pinned JDK and method: see `README.md`. This document is black-box
observation plus public documentation. No JDK source code was read.

Sources:

1. The public Java SE 25 Javadoc of `java.net.IDN` (docs.oracle.com).
2. RFC 3490 (IDNA: ToASCII and ToUnicode), RFC 3491 (Nameprep), RFC 3492
   (Punycode), RFC 3454 (stringprep).
3. Probes run with the pinned JDK's `jshell`:
   - `probes/idn.jsh` → `probes/idn.out.txt`: about 270 single cases.
   - `probes/psl.jsh` → `probes/psl.out.txt`: every non-ASCII label of the
     public suffix list bundled in `httpclient-4.5.14.jar`, run through
     `toUnicode` in its ACE form.

Scope: `IDN.toUnicode(String)`, which equals `toUnicode(input, 0)`. That is,
`ALLOW_UNASSIGNED` and `USE_STD3_ASCII_RULES` are both off. `IDN.toASCII(String)`
(`toASCII(input, 0)`) is covered only as far as `toUnicode`'s round-trip check
needs it (§7). The other flag values were not probed.

Consumer: Apache httpclient's `PublicSuffixMatcher` calls `IDN.toUnicode` on
each candidate domain suffix, which is already ASCII-lowercased, and looks the
result up in a map of public suffix rules. So this document cares about which
exact string comes back for each input. §9 has the consequences for that
consumer.

## 0. Notation

Strings are written in Java source notation: `"\u0440\u0444"` is the two-char
string U+0440 U+0444 (`рф`). Probe outputs use the same escaping for every
UTF-16 code unit outside U+0020..U+007E, so a supplementary character shows as
its surrogate pair (`"\uD840\uDC00"` is U+20000). "ACE prefix" is the string
`xn--`. "Label" means a substring between separators (§2).

## 1. API surface

| Call | Result |
|---|---|
| `IDN.toUnicode(null)` | throws `NullPointerException`. Message (helpful-NPE text, not a contract): `Cannot invoke "String.length()" because "s" is null` |
| `IDN.toASCII(null)` | the same `NullPointerException`, with the same message |
| `IDN.toUnicode(s)`, `s` not null | **never throws**. Every probed input returned a string. |
| `IDN.toASCII(s)`, `s` not null | returns a string, or throws `IllegalArgumentException` (§7.4) |

The Javadoc says: "ToUnicode never fails. In case of any error, the input
string is returned unmodified." Observed: the "input string" here is **the
label**, not the whole argument. Each label fails or succeeds on its own (§4),
and the separators are always rewritten (§2), even when nothing else changes.

## 2. Splitting into labels and re-joining

### 2.1 Separators

Exactly four characters split labels, in both `toUnicode` and `toASCII`. This
matches the Javadoc and RFC 3490 §3.1 requirement 1:

| Code point | Name |
|---|---|
| U+002E | FULL STOP `.` |
| U+3002 | IDEOGRAPHIC FULL STOP |
| U+FF0E | FULLWIDTH FULL STOP |
| U+FF61 | HALFWIDTH IDEOGRAPHIC FULL STOP |

These are not separators. Each one stays inside its label: U+FE52 SMALL FULL
STOP, U+2024 ONE DOT LEADER, U+FE12, U+0701, U+00B7, U+2E3C. Example:
`toUnicode("a\uFE52b")` → `"a\uFE52b"` (unchanged). U+FE52 and U+2024 become
U+002E under NFKC, but only inside nameprep of a label that is already split
off. That happens too late to split anything, and since the label is not
returned in its nameprepped form, nothing visible results (see §5).

### 2.2 Splitting rule

The input is split at every separator character. With `k` separators there
are `k + 1` labels, and any of them may be empty: leading, trailing and
consecutive separators all give empty labels. There is no trimming and no
limit on the number of labels.

### 2.3 Re-joining

The output is the converted labels **joined with U+002E**, whatever separator
the input used. `toUnicode` does this too, even though its Javadoc mentions the
rewrite only under `toASCII`. Empty labels stay empty in `toUnicode`, so the
number of labels and dots is preserved:

| Input | `toUnicode` result |
|---|---|
| `""` | `""` |
| `"."` | `"."` |
| `".."` | `".."` |
| `"\u3002"` | `"."` |
| `".\u3002\uFF0E\uFF61"` | `"...."` |
| `"a\u3002b"` | `"a.b"` (the labels are unchanged, but the separator is still rewritten) |
| `"A\u3002B"` | `"A.B"` |
| `"a\u3002b.c\uFF0Ed\uFF61e"` | `"a.b.c.d.e"` |
| `"a\uFF0E"` / `"\uFF0Ea"` | `"a."` / `".a"` |
| `"xn--p1ai\u3002xn--p1ai"` | `"\u0440\u0444.\u0440\u0444"` |
| `"xn--p1ai\u3002\u3002xn--p1ai"` | `"\u0440\u0444..\u0440\u0444"` |
| `".xn--p1ai."` | `".\u0440\u0444."` |
| `"\u516C\u53F8\u3002\u9999\u6E2F"` | `"\u516C\u53F8.\u9999\u6E2F"` (non-ASCII labels unchanged, separator rewritten) |

So `toUnicode(s)` equals `s` exactly when every label comes back unchanged
**and** `s` contains no U+3002, U+FF0E or U+FF61.

## 3. `toUnicode`: the per-label rule

Each label `L` is converted on its own. The JDK follows the steps of RFC 3490
§4.2, with the flags off:

1. **All-ASCII check** (RFC step 1). If every char of `L` is U+0000..U+007F,
   go to step 3 with `L` as it is. Nothing is checked: control characters,
   spaces, `_`, `*`, `/` and leading or trailing hyphens are all accepted,
   because `USE_STD3_ASCII_RULES` is off.
2. **Nameprep** (RFC step 2) for a label with any non-ASCII char. Apply
   Nameprep (RFC 3491, Unicode 3.2 tables, unassigned code points prohibited;
   §7.2). If Nameprep fails, the label **fails** (§4).
3. **ACE prefix check** (RFC step 3). Does the string from step 1 or 2 start
   with `xn--`, compared **ASCII-case-insensitively**? `XN--`, `Xn--` and
   `xN--` all count. If not, the label **fails**. This is the normal path for
   every non-IDN label.
4. **Strip the prefix** (RFC step 4): remove the first 4 chars.
5. **Punycode-decode** the rest (RFC step 5, RFC 3492 §6.2). If decoding
   fails, the label **fails**. Details in §3.1.
6. **Round-trip ToASCII** (RFC step 6): apply ToASCII with flag 0 to the
   decoded string (§7). If ToASCII fails, the label **fails**.
7. **Compare** (RFC step 7): the ToASCII result must equal the string from
   step 3 (the prefixed, post-Nameprep form), **ignoring ASCII case**. If not,
   the label **fails**.
8. **Success** (RFC step 8): the label's output is the decoded string from
   step 5.

**On failure the label's output is the original label `L`**, exactly as it was
in the input: not ASCII-lowercased, not nameprepped, not partly decoded. The
other labels are not affected.

### 3.1 Punycode decoding details (step 5)

Decoding follows RFC 3492 §6.2, with parameters base 36, tmin 1, tmax 26,
skew 38, damp 700, initial_bias 72 and initial_n 128 (RFC 3492 §5). Observed:

- **Delimiter.** The basic code points are everything before the **last**
  `-`. If there is no `-`, the basic part is empty and every char is a digit.
  The basic part may hold any ASCII char, even a space (`"xn--a b-dma"` →
  `"a b\u00E9"`).
- **Digits** are `a`..`z` (values 0..25) and `0`..`9` (values 26..35),
  case-insensitive (`"xn--P1AI"`, `"XN--55QX5D"` and `"xn--55QX5D"` all
  decode). Any other char in the digit part makes decoding fail:
  `"xn--a!b"`, `"xn--zz!"`, `"xn--55qx5d!"` and `"xn--_"` all fail.
- **No mixed-case annotation.** The uppercase/lowercase flag that RFC 3492
  Appendix A attaches to the last digit of each delta is **ignored**.
  `"xn--P1AI"` decodes to lowercase `"\u0440\u0444"`, not to `"\u0420\u0424"`.
  The case of **basic** code points is kept: `"XN--ABC-DMA"` → `"ABC\u00E9"`.
- **Incomplete or overflowing input fails.** `"xn--99999999999999a"` and
  `"xn--zzzzzzzzzzzzzzzzzz"` overflow or go past U+10FFFF and fail.
  `"xn--zzzzzzz"` happens to decode to `"\u7BA5\u7CEA\u7E16"` and round-trips.
- **Code points ≥ U+10000** come out as surrogate pairs (`"xn--j50i"` →
  `"\uD840\uDC00"`). A decoded lone surrogate (`"xn--ib9b"` = U+D800) is not a
  decoding error as such. It is caught by step 6, because surrogates are
  prohibited in Nameprep.

Whether a given malformed case fails in step 5 or in steps 6–7 cannot be seen
from outside, and does not matter: every failure has the same result.

## 4. Failure catalogue (`toUnicode`, single labels)

Every row returns the input unchanged. The "Why" column gives the RFC step
that rejects it, inferred from the matching `toASCII` probe where there is one.

| Input | Why it fails |
|---|---|
| `"xn--"` | empty Punycode decodes to `""`. ToASCII(`""`) is not `xn--`, or the label is empty. |
| `"xn---"`, `"xn----"` | the basic part is `""` or `"-"`, with no digits. The round trip does not reproduce the input. |
| `"xn--a"` | decodes to U+0080, which Nameprep prohibits (C.2.2) |
| `"xn--0"`, `"xn--9"`, `"xn--90"`, `"xn--a0"` | the digits do not form a complete integer, or decode to a prohibited code point |
| `"xn--abc-"`, `"xn--ABC-"`, `"xn--ab-"`, `"xn--a-"` | decode to pure ASCII (`"abc"` …). ToASCII of a pure-ASCII string is that string, without a prefix, so step 7 fails. |
| `"xn--a!b"`, `"xn--zz!"`, `"xn--55qx5d!"`, `"xn--_"` | invalid Punycode digit |
| `"xn--55qx5d-"`, `"xn--p1ai-"`, `"xn--p1ai--"` | the trailing `-` makes the whole rest the basic part, with no digits, so it decodes to ASCII and step 7 fails |
| `"xn--p1ai-a"` | decodes to `"p1ai\u0080"`, prohibited |
| `"xn--a-b-c"` | the basic part is `"a-b"` and the digit `c` gives a non-ASCII code point. ToASCII does not reproduce the input. |
| `"xn---p1ai"` | the leading `-` is the last delimiter, so the basic part is empty and it decodes to `"\u0440\u0444"`. ToASCII gives `xn--p1ai`, which is not `xn---p1ai`. |
| `"xn--99999999999999a"`, `"xn--zzzzzzzzzzzzzzzzzz"` | overflow or out of range |
| `"xn--p1ai\u00E9"`, `"xn--\u00E9"` | non-ASCII, so nameprepped first. The rest is not valid Punycode. |
| `"xn--zca"` (U+00DF ß) | ToASCII(`"\u00DF"`) = `"ss"` (B.2 case-folding). Differs from `xn--zca`. |
| `"xn--3xa"` (U+03C2 final sigma) | ToASCII gives `"xn--4xa"` (U+03C3) |
| `"xn--bc-3fa"` (`"\u00C4bc"`, uppercase Ä) | ToASCII gives `"xn--bc-uia"` (lowercase ä) |
| `"xn--s0ai"` (`"\u0420\u0424"`, uppercase Cyrillic) | ToASCII gives `"xn--p1ai"` |
| `"xn--ci8c"` (U+10400 DESERET CAPITAL LONG I) | ToASCII gives `"xn--hj8c"` (U+10428) |
| `"xn--9ca7331kdae"` (fullwidth `abc` + é) | NFKC. ToASCII gives `"xn--abc-dma"` |
| `"xn--9ca1619j"` (U+FB01 ligature + é) | NFKC. ToASCII gives `"xn--fi-cja"` |
| `"xn--9ca3620v"` (U+1D400 + é) | NFKC + case fold. ToASCII gives `"xn--a-bga"` |
| `"xn--9ca322v"` (U+3000 + é) | NFKC maps U+3000 to U+0020. ToASCII gives `"xn-- -bga"` |
| `"xn--ab-cja0003a"` (ZWJ), `"xn--ab-cja6992a"` (ZWNJ), `"xn--ab-5da5v"` (soft hyphen) | B.1 maps them to nothing. ToASCII gives `"xn--ab-cja"` |
| `"xn--ab-cja0439b"` (contains U+3002) | the decoded string contains a separator, so ToASCII gives something else |
| `"xn--a.b-dma"` | not one label: U+002E splits it into `"xn--a"` (fails) and `"b-dma"` (plain ASCII). The joined result equals the input. |
| `"xn--ib9b"` (U+D800), `"xn--a-9z5g"` (`"a\uDC00"`) | surrogate code points are prohibited (C.5) |
| `"xn--e28h"` (U+1F600), `"xn--tma"` (U+0237), `"xn--cj7a"` (U+9FA6), `"xn--9ca73d"` (U+0221 é) | unassigned in Unicode 3.2 (table A.1). Prohibited while `ALLOW_UNASSIGNED` is off. |
| `"xn--zn7c"` (U+FFFD), `"xn--1n7c"` (U+FFFF), `"xn--0y0c"` (U+E000), `"xn--1426e"` (U+E0001) | prohibited (C.6, C.4, C.3, C.9) |
| `"xn--a-zhc"` (`"\u05D0a"`), `"xn--9ca32wba"` (Hebrew é Hebrew) | bidi rule (RFC 3454 §6): RandALCat and LCat mixed |
| `"xn--1-ymc"` (`"\u06271"`), `"xn--1-zmc"` (`"1\u0627"`), `"xn--mgb0j"` (`"\u0627\u0661"`) | bidi rule: a string with RandALCat must start **and** end with RandALCat. U+0661 is AN, not RandALCat. |
| `"xn--" + "a"×56 + "-v6e"` (64 chars) and longer | decodes, but ToASCII of the result is 64 or more chars and fails the 63 limit (§6) |

Successful edge cases, for contrast:

| Input | Result |
|---|---|
| `"xn--ABC-dma"`, `"XN--ABC-DMA"` | `"ABC\u00E9"`: ToASCII gives `xn--abc-dma`, which equals the input ignoring case. The uppercase basic code points are kept. |
| `"xn--P1AI"`, `"XN--P1AI"`, `"Xn--p1ai"`, `"xN--p1ai"`, `"xn--P1ai"` | `"\u0440\u0444"` |
| `"XN--9CA"` | `"\u00E9"` |
| `"xn--a b-dma"` | `"a b\u00E9"`: no STD3 check |
| `"xn-- -bga"` | `" \u00E9"`: a leading space is accepted |
| `"xn--4xa"` | `"\u03C3"` |
| `"xn--mgba8e"` | `"\u0627\u0640\u0627"` (tatweel between alefs, valid bidi) |
| `"xn--j50i"` | `"\uD840\uDC00"` (U+20000, assigned in 3.2) |
| `"xn--hj8c"` | `"\uD801\uDC28"` (U+10428) |
| `"xn--" + "a"×55 + "-u3e"` (exactly 63 chars) | `"a"×55 + "\u00E9"` |

Mixed domains: each label fails or succeeds on its own.

| Input | Result |
|---|---|
| `"xn--zz!.xn--p1ai"` | `"xn--zz!.\u0440\u0444"` |
| `"xn--p1ai.xn--zca"` | `"\u0440\u0444.xn--zca"` |
| `"xn--p1ai\u3002xn--zz!"` | `"\u0440\u0444.xn--zz!"` (separator rewritten, failed label kept) |
| `"\u00C4BC.xn--p1ai"` | `"\u00C4BC.\u0440\u0444"` |
| `"xn--p1ai.\uD800"` | `"\u0440\u0444.\uD800"` |

## 5. Labels that are not ACE

### 5.1 ASCII labels without the prefix

They are returned unchanged, case included: `"COM"`, `"ABC.Def"`, `"a_b"`,
`"a b"`, `"*"`, `"-a"`, `"a\u0000b"`, `"a\u007Fb"`, `"xn-"`, `"xn-p1ai"`,
`"x--p1ai"` and `"ab--p1ai"` all come back as they went in. The prefix must
be exactly the four chars `x`, `n`, `-`, `-` at the start of the label, in
any ASCII case.

### 5.2 Non-ASCII labels

A non-ASCII label is nameprepped (step 2). If the nameprepped form does
**not** start with `xn--`, which is the usual case, the label fails step 3, and
the **original label is returned, not the nameprepped one**. All of these
come back unchanged:

`"\u516C\u53F8"`, `"\u0440\u0444"`, `"\u0420\u0424"` (uppercase stays
uppercase), `"\u00C4BC"`, `"\uFF21\uFF22\uFF23"` (fullwidth stays fullwidth),
`"\u00DF"`, `"\uFB01"`, `"\u3000"`, `"a\u00ADb"` (soft hyphen kept),
`"\u0221"` and `"\u0237"` (unassigned in 3.2), `"\uD800"`, `"a\uDC00b"`,
`"\uDC00\uD800"` (unpaired surrogates), `"\uD83D\uDE00"`, `"\uD835\uDC00"`,
`"\uE000"`, `"\uFFFD"`, `"\u06271"`, `"\u05D0a"` (invalid bidi), and
`"a\u0000\u00E9"`.

So for a non-ACE label, Nameprep success or failure makes no difference to
the output.

### 5.3 Non-ASCII labels that nameprep into an ACE label

Nameprep applies NFKC and removes the B.1 characters, so some non-ASCII
spellings of an ACE label become `xn--…` in step 2. They are then decoded like
any ACE label. The step 7 comparison is against the **nameprepped** form, so
these succeed:

| Input | Result |
|---|---|
| `"\uFF58\uFF4E--p1ai"` (fullwidth `xn`) | `"\u0440\u0444"` |
| `"\uFF38\uFF2E--p1ai"` (fullwidth `XN`) | `"\u0440\u0444"` |
| `"\uFF58\uFF4E\uFF0D\uFF0Dp1ai"` (fullwidth `xn－－`) | `"\u0440\u0444"` |
| `"xn--\uFF50\uFF11\uFF41\uFF49"` (fullwidth digits) | `"\u0440\u0444"` |
| `"\uFF58n--55qx5d"` | `"\u516C\u53F8"` |
| `"xn\u00AD--p1ai"` (soft hyphen inside the prefix, removed by B.1) | `"\u0440\u0444"` |
| `"\uFF58\uFF4E--zca"` | fails: `"\uFF58\uFF4E--zca"` returned unchanged |

## 6. Lengths

- **`toUnicode` has no length check of its own.** An ASCII non-ACE label of
  any length is returned unchanged: 64 and 300 chars were probed. A domain of
  5 × 63-char labels plus `.xn--p1ai` gives a 322-char result. No total
  length limit applies, to either input or output.
- An **ACE** label succeeds only if ToASCII of its decoded form passes the
  1..63 limit (§7.3). In practice the round trip also forces that form to equal
  the input ignoring case, so **an ACE label longer than 63 chars always
  fails**, and one of 63 chars or fewer may succeed. Probed: the 63-char
  `"xn--" + "a"×55 + "-u3e"` decodes. The 64- and 65-char ones are returned
  unchanged.
- The decoded output is not checked against 63. Thirty CJK characters from the
  34-char `"xn--55qaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"` decode fine.

## 7. `toASCII` (flag 0), as used by the round trip

### 7.1 Domain level

`toASCII` uses the same split at the four separators and the same join with
U+002E as `toUnicode`. Then:

| Input | Result |
|---|---|
| `""` | `""` |
| `"."` | `"."` |
| `"com."` | `"com."`: one trailing empty label is accepted |
| `".."`, `"a..b"`, `".com"` | `IllegalArgumentException: Empty label is not a legal name` |
| `"a\u3002b"` | `"a.b"` |
| 5 × 63-char labels joined by `.` | accepted. The result is 319 chars, so there is no total length limit. |

### 7.2 Per label: RFC 3490 §4.1 ToASCII

1. **All-ASCII labels** skip Nameprep and are returned **unchanged, case
   kept**: `"ABC"` → `"ABC"`, `"XN--P1AI"` → `"XN--P1AI"`, `"xn--zz!"` →
   `"xn--zz!"`, `"a b"`, `"a_b"`, `"-a"`, `"a\u0000b"`. Because STD3 rules are
   off, nothing is checked except the length (step 8). Because ASCII case
   survives, the comparison in step 7 of ToUnicode has to ignore case.
2. **Non-ASCII labels** go through Nameprep, RFC 3491 (stringprep profile,
   Unicode 3.2):
   - Map: table B.1 maps to nothing (U+00AD, U+200C, U+200D, …). Table B.2
     case-folds for NFKC (`ß` → `ss`, `Ä` → `ä`, `ς` → `σ`, U+10400 → U+10428).
   - Normalize with NFKC: fullwidth to ASCII, U+FB01 → `fi`, U+1D400 → `a`,
     U+3000 → U+0020, U+0340 → U+0300.
   - Prohibit tables C.1.2, C.2.2, C.3, C.4, C.5, C.6, C.7, C.8 and C.9, checked
     **after** mapping and normalization. U+0340 is in C.8 but becomes U+0300
     first: `toASCII("\u0340")` = `"xn--ksa"`. ASCII space and ASCII controls
     (C.1.1, C.2.1) are not in Nameprep's list: `toASCII("a\u0000\u00E9")` =
     `"xn--a\u0000-cja"`, and `toASCII("\u3000\u00E9")` = `"xn-- -bga"`.
   - Bidi (RFC 3454 §6): if any RandALCat char is present, there must be no
     LCat char, and the first and last chars must both be RandALCat.
   - Unassigned code points (table A.1, Unicode 3.2) are an error with flag 0.
3. If the nameprepped label is still non-ASCII, it must **not** start with
   `xn--` (ASCII-case-insensitive, after Nameprep). Otherwise:
   `IllegalArgumentException: The input starts with the ACE Prefix`
   (`"xn--\u00E9"`, `"XN--\u00E9"`, `"\uFF58\uFF4E--\u00E9"`).
4. Punycode-encode it (RFC 3492 §6.3) and prepend lowercase `xn--`. The
   encoder writes lowercase digits and no case annotation:
   `toASCII("\u0420\u0424")` = `"xn--p1ai"`. Basic code points keep their
   post-Nameprep form, which is lowercase because B.2 folded them:
   `toASCII("ABC\u00E9")` = `"xn--abc-dma"`.
5. If Nameprep produced pure ASCII, that ASCII string is the result, with no
   prefix: `toASCII("\u00DF")` = `"ss"`, `toASCII("\uFF41\uFF42\uFF43")` =
   `"abc"`.

### 7.3 Length

The result label must be 1..63 chars. Otherwise:
`IllegalArgumentException: The label in the input is too long`. Examples:
`"a"×64`, `"a"×56 + "\u00E9"` (ACE would be 64 chars), and `"a"×64 + ".com"`.
`"a"×63` and `"a"×55 + "\u00E9"` (ACE of exactly 63 chars) are accepted.

### 7.4 `toASCII` exception messages

All are `IllegalArgumentException`. Where the message ends with the input,
the input is appended verbatim. Some messages put a space before it and some
do not:

| Trigger | `getMessage()` |
|---|---|
| empty label (not the only label, not the final one) | `Empty label is not a legal name` |
| label over 63 | `The label in the input is too long` |
| nameprepped non-ASCII label starts with `xn--` | `The input starts with the ACE Prefix` |
| prohibited code point (`"\uD800"`, `"\uFFFD"`, `"\uE000"`, `"\u0080"`) | `java.text.ParseException: A prohibited code point was found in the input<input>` (no space) |
| unassigned code point (`"\u0221"`, `"\u0237"`, `"\uD83D\uDE00"`) | `java.text.ParseException: An unassigned code point was found in the input <input>` (one space) |
| bidi violation (`"\u06271"`, `"1\u0627"`, `"\u0627\u0661"`, `"\u05D0a"`) | `java.text.ParseException: The input does not conform to the rules for BiDi code points.<input>` (no space) |

`toUnicode` never shows any of these.

## 8. Where the JDK differs from the RFCs or the Javadoc

1. **Rejoining with U+002E.** RFC 3490 defines ToUnicode per label and leaves
   the handling of separators in a whole domain to the application. The JDK
   always rewrites U+3002, U+FF0E and U+FF61 to U+002E in `toUnicode` output,
   even when no label changes. The `toUnicode` Javadoc does not mention this;
   the `toASCII` Javadoc mentions it only for `toASCII`.
2. **"The input string is returned unmodified"** (Javadoc) applies per label.
   It does not apply to the whole argument (§4, mixed domains).
3. **Mixed-case annotation** (RFC 3492 Appendix A, optional in the RFC) is
   neither produced nor honoured. Uppercase digits decode like lowercase ones.
   This is permitted by the RFC.
4. **Empty labels.** `toUnicode` passes them through, so `".."` stays `".."`.
   `toASCII` rejects them, except a single trailing one and the lone `"."`.
   RFC 3490 says nothing about empty labels inside ToUnicode.
5. Everything else probed matches RFC 3490 §4.1 and §4.2, RFC 3491 and RFC 3492.
   That includes ASCII-case-insensitive prefix detection and comparison, the
   original label returned on failure, and Unicode 3.2 as the repertoire.

## 9. Notes for the `PublicSuffixMatcher` consumer

For an input that is ASCII-lowercased, all ASCII, and uses only `.` as
separator (the usual DNS-name case), the output of `IDN.toUnicode` is:

- every label that does not start with `xn--`: unchanged;
- every `xn--` label: its Punycode decoding if that decoding passes the
  IDNA2003 round trip (Nameprep and bidi under Unicode 3.2, unassigned
  prohibited, ToASCII result equal to the label ignoring case, label of 63 chars
  or fewer). Otherwise the label unchanged;
- joined with `.`; empty labels and leading or trailing dots are kept.

When the input contains non-ASCII text, its non-ACE labels also come back
unchanged, including uppercase non-ASCII letters, which ASCII lowercasing does
not touch. The only rewrites are separators U+3002, U+FF0E and U+FF61 → `.`,
and labels that nameprep into `xn--…` (§5.3).

IDNA2008-only labels (`ß`, `ς`, ZWJ/ZWNJ, characters added after Unicode 3.2)
are **not** decoded and stay in their `xn--` form. A rule stored in Unicode in
the suffix map does not match them.

`probes/psl.jsh` checks this against the suffix list that is actually bundled
in `httpclient-4.5.14.jar` (`mozilla/public-suffix-list.txt`, dated
2022-11-29 in the jar). It found 467 rules containing non-ASCII and 447
distinct non-ASCII labels. For **every** one of them,
`toUnicode("xn--" + Punycode(label))` returned the label, and every whole rule
in ACE form came back equal to the rule (with a `!` prefix stripped). With
that list, the IDNA2003 limits above never make an ACE suffix miss its
Unicode rule. A different (newer) list was not checked (see Open points).

## 10. Open points

- The `httpclient5` jars in the distribution carry their own, newer suffix
  list. It was not probed: the jars sit under distribution module directories
  named `x-pack-*`/`workload-identity`, so they were left alone. Rerunning
  `probes/psl.jsh` with its jar path changed would show whether any newer
  label (for example one using a code point unassigned in Unicode 3.2) fails
  the IDNA2003 round trip.
- `ALLOW_UNASSIGNED` and `USE_STD3_ASCII_RULES` were not probed.
- The step at which an individual malformed ACE label fails (decode error or
  round-trip mismatch) is not observable. The result is the same either way.
