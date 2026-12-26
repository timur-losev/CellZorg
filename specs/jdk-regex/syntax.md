# JDK regular expressions as seen from Painless: pattern syntax

Method: **clean-room, black-box**. No JDK source code was read: no `src.zip`, no
OpenJDK repository and no decompiled classes. Every rule below comes from one of
two places:
- the public Java SE 25 Javadoc of `java.util.regex.Pattern`, `Matcher` and
  `PatternSyntaxException`, marked **(doc)**;
- black-box probes against the Elasticsearch 9.6.0 reference node, marked
  **(probed)**.

The Painless parts (regex literals, flag letters, the limit factor) were read
from the triple-licensed Painless module of Elasticsearch 9.6.0
(`modules/lang-painless`), under the AGPL election. They are described here as
behaviour, not as code structure.

JDK observed, from `GET /_nodes/jvm` on the reference node:

```
version:    27.0.1.1
vm_name:    OpenJDK 64-Bit Server VM
vm_version: 27.0.1.1+4-22
```

The reference node runs on Windows. This matters for one detail: the line
separator inside `PatternSyntaxException` messages is `\r\n` there (errors.md §1).

Companion files:
- `matching.md`: matching semantics.
- `api.md`: the whitelisted Pattern and Matcher API, replacement strings and split.
- `errors.md`: compile-error messages, how Painless reports them, and the
  regex limit factor.

Probe drivers live in `probes/tools/`. Raw outputs live in `probes/*.txt`, with
`probes/*.jsonl` where present. Each section cites the probe file it comes from.

Conventions:
- Patterns are written as Painless regex literals, `/pattern/flags`.
- Inputs are written as Java strings with `\uXXXX` escapes.
- Offsets are UTF-16 code-unit offsets, as in the Java API.
- `F[...]` is the list of successive `find()` matches, written as
  `start-end"text"(g1,g2,…)`. A group that did not take part is `_`.
- `M[...]` is the result of `matches()` and `L[...]` the result of `lookingAt()`.
  `no` means no match.

---

## 0. How a pattern reaches the engine in Painless

- Scripts **cannot compile a pattern from a string**. `Pattern.compile`,
  `String.matches(String)`, `String.split(String)` and
  `String.replaceAll(String,String)` are not whitelisted (probed:
  p14_painless). Every pattern is therefore a **regex literal** compiled while
  the script compiles.
- Lexing of a literal:
  - A literal is `/`, then one or more body characters, then `/`, then zero or
    more flag letters from `c i l m s U u x`.
  - A body character is either `\` followed by any character except a newline,
    or any character except `/` and newline.
  - The body ends at the first `/` that is not escaped.
  - A `/` starts a literal only when the previous token is not one of: `)`, `]`
    (RBRACE), an identifier, a number literal, or a `.id` / `.123` access.
    Otherwise `/` is division. For example, `a /b/g` with `a`, `b` and `g` as
    variables divides (probed: `return a /b/g` → `2`).
  - `//` starts a line comment, so an empty regex cannot be written.
    `'a' =~ //;` fails: "unexpected character [//;]".
  - A flag letter outside the set ends the token. `/a/g` fails at parse time
    with `unexpected token ['g'] was expecting one of [{<EOF>, ';'}].`
- **The body is passed to the regex compiler verbatim**, with no Painless
  unescaping:
  - `/a\/b/` compiles the pattern `a\/b`. `pattern()` returns `a\/b`, and the
    `\/` matches a literal `/`.
  - `/\\/` is the pattern `\\` and matches one backslash.
  - A body can never end in a lone backslash. So "Unescaped trailing backslash"
    is reachable only through `\c\` (errors.md).
  - A literal cannot contain a raw newline. Write `\n` instead. Other raw
    control characters, including TAB and U+2028, are accepted as body
    characters.
- Flag letters map to `Pattern` flags. Each letter may repeat; `/a/ii` is the
  same as `/a/i`.

  | letter | flag | value | inline equivalent |
  |---|---|---|---|
  | `c` | CANON_EQ | 128 | none in the doc, but `(?c)` is accepted (§9) |
  | `i` | CASE_INSENSITIVE | 2 | `(?i)` |
  | `l` | LITERAL | 16 | none |
  | `m` | MULTILINE | 8 | `(?m)` |
  | `s` | DOTALL | 32 | `(?s)` |
  | `U` | UNICODE_CHARACTER_CLASS | 256 (reported as 320, §9) | `(?U)` |
  | `u` | UNICODE_CASE | 64 | `(?u)` |
  | `x` | COMMENTS | 4 | `(?x)` |
  | none | UNIX_LINES | 1 | `(?d)` only |

  The numeric values come from `Pattern.flags()` (probed: p11_api,
  p12_api2). `/x/cilmsUux.flags()` is `510`.
- Painless also has an error message for an unknown flag letter:
  `invalid regular expression: unknown flag [<c>]`. It is unreachable, because
  the lexer only accepts the eight letters above.
- A regex literal used as a statement fails at compile time:
  `not a statement: regex constant [a] with flags [] not used`. Assigning to one
  fails too: `invalid assignment: cannot assign a value to regex constant [a]
  with flags []`.
- `x =~ /p/` is "find". `x ==~ /p/` is "matches". The left operand is cast to
  `String`. With `def x = 12` the cast fails at runtime with ClassCastException
  `cannot implicitly cast def [int] to java.lang.String`. A null left operand
  raises NullPointerException (api.md §10). The right operand must be a
  `Pattern`; `'a' =~ 'a'` fails at compile time with
  `Cannot cast from [java.lang.String] to [java.util.regex.Pattern].`

---

## 1. Literal characters and escapes

### 1.1 Plain characters

Any character other than the metacharacters `\ [ ] ( ) { } . * + ? ^ $ |` is
itself.

`]` and `}` outside a class are also plain:
- `/a]/` matches `a]`.
- `/a}/` matches `a}`.

`{` is plain only in the special cases of §6.4. Otherwise it is an error.

Supplementary characters written directly in the pattern are single code points
(`/😀/` matches U+1F600).

### 1.2 Backslash escapes (probed: p03_escapes, p02_errors, p02b_errors)

| escape | meaning | probe |
|---|---|---|
| `\t \n \r \f \a \e` | U+0009 U+000A U+000D U+000C U+0007 U+001B | matches `"\u0009\u000A\u000D\u000C\u0007\u001B"` |
| `\0n`, `\0nn`, `\0mnn` | octal; at most 3 octal digits after the `0`; a 3-digit value is only taken when the first digit is 0–3 | `\0101`=`A`, `\077`=`?`, `\00`=U+0000, `\0400`=U+0020 followed by `0`, `\0777`=`?` followed by `7`, `\0378`=U+001F followed by `8` |
| `\xhh` | exactly 2 hex digits, either case | `\x41\xe9\xFF` |
| `\x{h…h}` | 1 or more hex digits, value ≤ 0x10FFFF; leading zeros allowed | `\x{0}`, `\x{1F600}`, `\x{0000000041}` |
| `\uhhhh` | exactly 4 hex digits | `\u0041`; a high+low surrogate pair written as two escapes is one supplementary character (`\uD83D\uDE00` matches U+1F600); a lone escaped surrogate is a lone surrogate (§matching 7) |
| `\cX` | the character whose value is X XOR 0x40, for any X | `\cA`=U+0001, `\c@`=U+0000, `\c?`=U+007F, `\c[`=U+001B, `\ca`=`!` (U+0021), `\cé`=`©` (U+00A9), `\c1`=`q` |
| `\N{name}` | the character with that Unicode name; case-insensitive (`\N{latin small letter a}` works); works in classes and as range ends | `\N{GRINNING FACE}`; `[\N{DIGIT ONE}-\N{DIGIT THREE}]` |
| `\\` | backslash | |
| `\` + any non-letter, non-digit | that character literally | `\.\*\\\/\-\ \@\_\<\'\"` all literal |
| `\` + a non-ASCII letter | that character literally | `\é`, `\Ω`, `\ä` compile and match themselves |
| `\1`…`\9`, `\nn…` | back reference (§7) | |
| `\k<name>` | named back reference (§7) | |
| `\Q … \E` | quote (§1.3) | |

ASCII letters that are not defined escapes are compile errors with
"Illegal/unsupported escape sequence". These include `\y \i \m \o \q \j \g \K
\l \L \U \M \O \I \T \Y`, and `\E` without a preceding `\Q`.

The full list of letter escapes that **are** accepted:
- `t n r f a e x u c N 0` (§1.2);
- `d D s S w W h H v V R X p P` (§3, §4);
- `b B A G Z z` (§5);
- `k Q E` (§1.3, §7).

Not probed: whether `\b` (word boundary) and `\B` are rejected inside a class
in every form. `[\b]` and `[\B]` give "Illegal/unsupported escape sequence"
(probed).

Errors for malformed escapes: errors.md §2.

### 1.3 Quoting `\Q…\E` (probed: p03_escapes, p04_classes)

- Everything between `\Q` and the next `\E` is literal.
- A missing `\E` quotes to the end of the pattern (`/\Q.*/` matches `.*`).
- `\Q\E` is empty. `/\Q\E/` matches the empty string at every position.
- A quantifier after `\E` applies only to the **last quoted character**:
  - `/\Qab\E+/` on `abbb` → `0-4`;
  - `/\Q.*\E+/` on `.*.*` → `0-2 2-4`, because `+` applies to `*`.
- `/a\Q\E+/` applies `+` to `a`.
- Inside a class, quoted characters are class members, never range or operator
  syntax:
  - `[\Qa-c\E]` = {`a`, `-`, `c`};
  - `[\Q^a\E]` = {`^`, `a`};
  - `[\Q]\E]` = {`]`};
  - `[a-\Qz\E]` = the range a–z.
- `[\Q\E]` and `[\Q]` are "Unclosed character class".
- Quoting changes error indexes: errors.md §1.3.

---

## 2. Character classes (probed: p04_classes, p02_errors, p02b_errors)

### 2.1 Elements

- A single character, or any escape that denotes one character.
- A range `x-y`, where both ends are single characters (escapes allowed,
  including `\x{…}`, `\N{…}` and `\Q…\E`). It requires x ≤ y by code point.
  `[b-a]` fails with "Illegal character range".
- A range end cannot be a class escape. `[a-\d]` fails with "Illegal character
  range". `[\d-z]` is legal and means {digits, `-`, `z`}.
- Predefined and property classes: `\d \D \s \S \w \W \h \H \v \V \p{…} \P{…}`.
  `\R`, `\X`, `\b`, `\B`, `\A`, `\k<…>` and back references inside a class fail
  with "Illegal/unsupported escape sequence".
- A nested class `[...]`, which is a union.
- `&&` intersection.

### 2.2 Literal `-`, `]`, `^`, `[`

- `-` is literal when it cannot form a range:
  - first (`[-a]`);
  - last (`[a-]`);
  - right after a range (`[a-c-e]` = a–c, `-`, `e`; probed, `d` is not
    matched);
  - right after a class escape (`[\d-z]`);
  - escaped (`[a\-z]`).
- `]` immediately after `[` or `[^` is a literal member:
  - `[]a]` = {`]`, `a`};
  - `[^]a]` = anything except `]` and `a`;
  - `[]` alone, and `[^]` alone, are "Unclosed character class".
- A `]` after a complete class is a literal outside the class. `[a]]` matches
  the two characters `a]`.
- `^` is negation only right after `[`. Elsewhere it is literal (`[$^]`).
- `.`, `$`, `*`, `+`, `?`, `(`, `)`, `{`, `|` are literal inside a class.
- An unescaped `[` inside a class opens a nested class. `[[a]` fails with
  "Unclosed character class".
- POSIX bracket syntax is **not** supported. `[[:alpha:]]` is a nested class
  with the members `: a l p h` (probed).

### 2.3 Union, intersection, negation

- Juxtaposition is union. `[a-d[m-p]]` = `[a-dm-p]`.
- `&&` is intersection and has the lowest precedence. Each operand is the
  union of the elements on its side:
  - `[a-z&&[def]]` = {d,e,f};
  - `[a-z&&def]` = {d,e,f};
  - `[a-c&&[^b]x]` = a–c ∩ ([^b] ∪ {x}) = {a, c};
  - `[x[a-c]&&[b-d]]` = {b, c};
  - `[a-c&&b-d&&c]` = {c}.
- An empty operand of `&&` is ignored:
  - `[a&&]` = {a};
  - `[&&a]` = {a};
  - `[ab&&bc&&]` = {b};
  - `[a&&&&b]` = a ∩ b = ∅.

  `[&&]` alone fails with "Bad class syntax".
- **A leading `^` negates the whole class expression, including nested classes
  and intersections.** Probed:
  - `[^a[b]]` on `abc` → only `c`;
  - `[^[a]b]` → only `c`;
  - `[^a&&b]` → matches `a`, `b` and `c` (= ¬(a∩b), which is everything);
  - `[^a-c&&b]` → everything but `b`;
  - `[^ab&&[^a]]` → everything but `b`;
  - `[^\d&&[0-5]]` → `a` matches, `3` does not.
- A negated class matches line terminators and whole supplementary characters:
  - `[^abc]` matches `\n`;
  - `[^a]` on U+1F600 matches 2 chars.

### 2.4 Flags inside classes

- With `i` (ASCII case-insensitivity), ranges and members match the other ASCII
  case:
  - `[a-c]/i` matches `B`;
  - `[A-C]/i` matches `b`;
  - `[^a]/i` does not match `A`.
- Non-ASCII members are not folded under `i` alone:
  - `[é]/i` does not match `É`;
  - `[k]/i` does not match U+212A KELVIN SIGN.
- With `iu` (CASE_INSENSITIVE plus UNICODE_CASE), members and ranges use
  Unicode simple case equivalence (matching.md §5):
  - `[k]/iu` matches U+212A;
  - `[a-z]/iu` matches U+212A and U+017F (long s);
  - `[\u212a-\u212b]/iu` matches `k` and `å`;
  - `[^k]/iu` does not match U+212A.
- With `x` (COMMENTS), whitespace inside a class is ignored and `#` starts a
  comment, even inside a class:
  - `[a b]/x` = {a, b};
  - `[a -c]/x` = the range a–c;
  - `[\ ]/x` matches a space;
  - `[a#b]/x` fails with "Unclosed character class", because the comment
    swallows `b]`.

  This contradicts the old "Comparison to Perl 5" paragraph of the Javadoc but
  agrees with the COMMENTS flag documentation.

### 2.5 Surrogates in classes (probed: p04_classes, p10_more)

- Members and ranges work on code points:
  - `[\x{1F600}-\x{1F602}]` matches U+1F601 as 2 chars;
  - `[\uD83D\uDE00]` is the single member U+1F600 and does not match a lone
    `\uD83D`.
- A class with a lone surrogate member matches only an unpaired surrogate.
  `[\uD83D]` matches the `\uD83D` at offset 3 of `"😀 \uD83D"`, not the first
  half of the pair. `[^\uD83D]` on U+1F600 matches the whole pair.
- `[\uD800-\uDFFF]` matches only unpaired surrogates.

---

## 3. Predefined classes (probed: p05_predef)

Membership as observed (code points in hex). Without `U`:

| class | members | notably not members |
|---|---|---|
| `.` | everything except line terminators `A D 85 2028 2029` | with `s`: everything; with `(?d)`: everything except `A` |
| `\d` | `0-9` | Arabic-Indic digits, fullwidth digits |
| `\s` | `9 A B C D 20` | `1C–1F`, `85`, `A0`, `2028`, `3000` |
| `\w` | `a-z A-Z 0-9 _` | everything non-ASCII |
| `\h` | `9 20 A0 1680 180E 2000–200A 202F 205F 3000` | `200B`, `FEFF` |
| `\v` | `A B C D 85 2028 2029` | |
| `\D \S \W \H \V` | complements, including supplementary characters | |

With `U` (UNICODE_CHARACTER_CLASS):
- `\d` = gc Nd. `660 6F0 966 FF10 1D7CE` match; `B2`, `BD` and `2160` do not.
- `\s` = White_Space: `9 A B C D 20 85 A0 1680 2000–200A 2028 2029 202F 205F
  3000`. Not `180E`, `200B`, `FEFF` or `1C–1F`.
- `\w` = Alphabetic ∪ Mn ∪ Me ∪ Mc ∪ Nd ∪ Pc ∪ Join_Control. `AA B5 BA C0 DF
  E9 131 300 345 488 5D0 660 903 2160 200C 200D 203F 2040 FF3F 10400 3007`
  match. `-`, `$`, space and `1F600` do not.
- `\h`, `\v` and `.` are unchanged by `U`.

`\R` (probed: p08_anchors):
- It is the same as `(?:\r\n|[\n\u000B\u000C\r\u0085\u2028\u2029])`. It is
  **not atomic**: `/\R\n/` matches `"\r\n"` by backtracking `\R` to `\r`.
  `(?>\R)\n` does not match.
- `(?d)` does not change `\R`.

`\X` is an extended grapheme cluster (probed: p08_anchors):
- `e\u0301` is one cluster, and so is `\r\n`.
- A flag pair (`🇺🇸`) is one cluster; a third flag starts a new one.
- A ZWJ emoji sequence with a skin-tone modifier is one cluster.
- A Hangul L+V+T sequence is one cluster.
- A prepend U+0600 joins the next character.
- `a\u0903` is one cluster.
- A lone surrogate is its own cluster.

The full UAX #29 rule set was not probed exhaustively.

`\N` without `{` is an error: "Illegal character name escape sequence".

---

## 4. Property classes `\p{…}` / `\P{…}` (probed: p06_propnames, p07_propmembers)

### 4.1 Name forms accepted

`\pX` with a single letter is the same as `\p{X}`: `\pL`, `\pN`, `\pZ` and
`\PL` are accepted. `\pX` with an unknown letter is an error.

| form | case sensitivity | examples accepted | examples rejected |
|---|---|---|---|
| POSIX names | exact case | `Lower Upper ASCII Alpha Digit Alnum Punct Graph Print Blank Cntrl XDigit Space`, also with an `Is` prefix (`IsLower`, `IsPunct`) | `LOWER`, `lower` |
| `all` | exact | `\p{all}` matches everything | `IsAll`, `Any` |
| Java methods | exact | `javaLowerCase javaUpperCase javaWhitespace javaMirrored javaLetter javaDigit javaLetterOrDigit javaAlphabetic javaIdeographic javaTitleCase javaDefined javaSpaceChar javaISOControl javaIdentifierIgnorable javaJavaIdentifierStart javaJavaIdentifierPart javaUnicodeIdentifierStart javaUnicodeIdentifierPart` | `javalowercase`, `JavaLowerCase`, `javaFoo` |
| General category | exact, optional `Is` | `L Lu Ll Lt Lm Lo M Mn Mc Me N Nd Nl No P Pc Pd Ps Pe Pi Pf Po S Sm Sc Sk So Z Zs Zl Zp C Cc Cf Cs Co Cn`, plus `LC` (cased letter: Lu∪Ll∪Lt) and `LD` (letter or Nd); `IsL`, `IsLu`, `IsSc` | `lu`, `LU`, `Islu`, `isLu`, `Uppercase_Letter`, `IsCurrency_Symbol` |
| `gc=` / `general_category=` | key in any case, value exact | `gc=Lu`, `GC=Lu`, `General_Category=Lu`, `gc=L`, `gc=LC` | `gc=lu`, `gc=Uppercase_Letter` |
| Script | after `Is`: any case; alias or full name | `IsLatin IsLATIN Islatin IsLatn IsGreek IsCommon IsInherited IsHan IsUnknown` | `\p{Latin}` without a prefix |
| `script=` / `sc=` | key and value in any case | `script=Latin sc=Latn sc=latin Script=Latin script=LATIN` | `script=Foo` |
| Block | after `In`: any case, spaces/underscores/hyphens as in Java block names | `InGreek InGREEK Ingreek InGreekandCoptic InGreekAndCoptic InBasicLatin InBasic_Latin InBASIC_LATIN InLatin-1Supplement InLatin_1_Supplement InEmoticons` | `InGreek_and_Coptic`, `InGreek_And_Coptic` |
| `block=` / `blk=` | key in any case | `block=Greek blk=Greek Block=Greek blk=BasicLatin` | `block=Foo` |
| Binary property | `Is` required; name case-insensitive, `_` optional | `IsAlphabetic Isalphabetic IsIdeographic IsLetter IsLowercase IsUppercase IsTitlecase IsPunctuation IsControl IsWhite_Space IsWhiteSpace IsWHITE_SPACE IsDigit IsHex_Digit IsHexDigit IsJoin_Control IsJoinControl IsNoncharacter_Code_Point IsAssigned IsEmoji IsEmoji_Presentation IsEmoji_Modifier IsEmoji_Modifier_Base IsEmoji_Component IsExtended_Pictographic` | `isalphabetic`, `IsWhite-Space`, `IsEmojiPresentation`, `IsExtendedPictographic`, `IsMath`, `IsDash`, `IsRadical`, `Alphabetic`, `White_Space`, `Emoji` |
| other `key=value` | | | `foo=Bar` is "Unknown Unicode property {name=<foo>, value=<Bar>}" |

Open questions:
- Why `IsEmoji_Presentation` is accepted but `IsEmojiPresentation` is not, while
  `IsWhiteSpace` and `IsHexDigit` are both accepted. The emoji names appear to
  need their underscores.
- The exact list of accepted block-name spellings follows Java's block name
  lookup, which was not enumerated.

### 4.2 Membership (probed sample; full table in probes/p07_propmembers.txt)

- POSIX classes without `U` are ASCII only, as documented:
  - `\p{Lower}` = a–z;
  - `\p{Punct}` = the 32 ASCII punctuation characters (`_` and `$` included);
  - `\p{Graph}`, `\p{Print}`, `\p{Blank}` (`9 20`), `\p{Cntrl}` (`0–1F 7F`),
    `\p{XDigit}`, `\p{Space}` (`9–D 20`).
- With `U` they follow the doc's UNICODE_CHARACTER_CLASS table:
  - `\p{Lower}`/U = Lowercase: `61 AA B5 DF E9 2B0 345 3B1 2071 2170 24D0`;
  - `\p{Punct}`/U = gc P;
  - `\p{Blank}`/U = `9 20 A0`;
  - `\p{XDigit}`/U adds `660` and `FF21`;
  - `\p{Graph}`/U excludes whitespace, Cc, Cs and Cn but includes `AD`, `FEFF`
    and `E000`.
- `\p{javaLowerCase}` equals Lowercase in the sample (`AA`, `2B0`, `345`, `2170`
  and `24D0` are members).
- `\p{javaWhitespace}`: sampled members `9 A 1F 20 2028 2029`; sampled
  non-members `85 A0 FEFF`. The full set follows `Character.isWhitespace`.
- `\p{javaIdentifierIgnorable}`: sampled members `0 7F 85 AD FEFF`; `9`, `A`
  and `1F` are not members. The full set follows
  `Character.isIdentifierIgnorable`.
- `\p{javaISOControl}`: `0 9 A 1F 7F 85`.
- `\p{javaDefined}`: everything except `FFFF` and `378` in the sample.
- `\p{IsLatin}` includes `AA`, `2071`, `2160`, `212A` and `FF21`.
- `\p{IsCommon}` includes ASCII punctuation, digits, controls, `B5` (micro
  sign), `2135`, `24B6` and emoji.
- `\p{IsInherited}` includes `300` and `345`.
- `\p{IsUnknown}` matches unassigned (`378`, `FFFF`), private-use (`E000`) and
  lone surrogate code points.
- `\p{InGreek}` includes unassigned code points of the block (`378`).
- `\p{Cn}` matches `FFFF` and `378`. `\p{Cs}` matches a lone surrogate.
- **Case-insensitive flag and properties (quirk, probed):**
  - Under `i` or `iu`, `\p{Lu}`, `\p{Ll}` and `\p{Lt}` all match **any cased
    letter** (Lu ∪ Ll ∪ Lt): `41 61 C0 E9 212A 3A3 3C2 3C3 1C5` all match. They
    do not match `2160`/`2170`, which are Nl.
  - `\p{javaLowerCase}`, `\p{javaUpperCase}`, `\p{IsLowercase}`,
    `\p{IsUppercase}` and `\p{IsTitlecase}` under `i` match the union of
    Lowercase, Uppercase and Titlecase (`2160` and `2170` included).
  - `\p{Lower}` and `\p{Upper}` under `i` (with or without `u`) match `A–Z` and
    `a–z` only.
  - The negations follow the same widening. `\P{Lower}/i` excludes both `a` and
    `A`; `\P{Lu}/i` matches none of `A a À é K`. `[^\p{Lower}]/i` behaves the
    same as `\P{Lower}/i`.

---

## 5. Boundary matchers (probed: p08_anchors, p09_quant_groups)

| construct | meaning |
|---|---|
| `^` | start of input; with `m`, also after any line terminator that is not at the end of input |
| `$` | end of input, or before a line terminator that ends the input; with `m`, before any line terminator or at end |
| `\A` | start of input (or region, see api.md §6) |
| `\z` | end of input |
| `\Z` | as `$` without `m` |
| `\b`, `\B` | word boundary, non-boundary (matching.md §6) |
| `\b{g}` | extended grapheme cluster boundary |
| `\G` | end of the previous match; at the first find, the search start |

Exact positions, terminator handling and `\r\n` treatment: matching.md §4.

`\b{` followed by anything other than `g}` is an error:
- `\b{x}` and `\b{` give "Illegal repetition";
- `\b{g` gives "Illegal/unsupported escape sequence".

---

## 6. Quantifiers (probed: p09_quant_groups, p03_escapes, p14_misc)

### 6.1 Forms

- Greedy: `X? X* X+ X{n} X{n,} X{n,m}`.
- Reluctant: the same forms followed by `?`.
- Possessive: the same forms followed by `+`.

Counts:
- `n` and `m` are decimal and must fit a signed 32-bit int. `x{2147483647}` and
  `x{1,2147483647}` compile; `x{2147483648}` fails with "Illegal repetition
  range".
- `{n,m}` with n > m fails with "Illegal repetition range".
- `{,m}` is not supported: "Illegal repetition".
- `{0}` and `{0,0}` match the empty string.
- Other malformed braces give "Illegal repetition" or "Unclosed counted
  closure" (errors.md §2).

### 6.2 Stacking

- A second `*`, `+` or `?` after a complete quantifier fails with "Dangling meta
  character". Examples: `a**`, `a*+*`, `a+?+`, `a??*`, `a{1}*`.
- **A counted quantifier `{…}` that directly follows another quantifier is
  silently ignored** (quirk, probed):
  - `/a{1}{2}/` on `aaa` → `0-1 1-2 2-3`;
  - `/a{2}{2}/` on `aaaaaa` → three matches of `aa`;
  - `/a{1,2}{3}/` on `aaaa` → `0-2 2-4`;
  - `/a*{2}/` behaves like `a*`;
  - `/a?{3}/` like `a?`.

  Wrap the operand in a group to repeat it: `/(?:a{1}){2}/` on `aaa` → `0-2`.
- **A counted quantifier at the very start of the pattern, or right after `(`
  or `|`, is ignored** (quirk, probed): `/{1}a/` on `aa` → `0-1 1-2`.
  However, `{` alone (`/{/`) is "Illegal repetition near index 1".
- `*`, `+` or `?` at the start of the pattern, of a group or of an alternative
  is "Dangling meta character": `*a`, `(*a)`, `a|*b`. So is any of them after
  an inline flag group: `(?i)*`.

### 6.3 Quantifying zero-width constructs

Zero-width assertions accept quantifiers:
- `^*`, `$*`, `\b+`, `(?=a)*` and `(?=a)+a` compile.
- A quantified assertion behaves as the assertion if the minimum is ≥ 1, and as
  optional if the minimum is 0: `/(?=a)*b/` matches `b`.

### 6.4 COMMENTS mode and braces

With `x`:
- `a{2 }` and `a{1, 2}` compile: blanks after a digit or comma are skipped.
- `a {2}` compiles: blanks before `{` are skipped.
- `a{ 2 }` and `a { 2}` are "Illegal repetition": a blank right after `{` is
  not allowed.

---

## 7. Groups and back references (probed: p09_quant_groups, p02_errors, p02b_errors, p03_escapes)

### 7.1 Group kinds

| syntax | captures | notes |
|---|---|---|
| `(X)` | yes | numbered by its `(` from left to right |
| `(?<name>X)` | yes | also numbered |
| `(?:X)` | no | |
| `(?flags)` / `(?flags-flags)` | no | sets flags for the rest of the enclosing group (§9) |
| `(?flags-flags:X)` | no | flags only inside X |
| `(?>X)` | no | atomic: once X matches, no backtracking into it (`/(?>a+)a/` never matches; `/(?>a\|ab)c/` does not match `abc`) |
| `(?=X)` `(?!X)` | no | lookahead; capturing groups inside a positive lookahead keep their values (`/(?=(a)b)\|c/` on `abc` → `0-0(0-1)`) |
| `(?<=X)` `(?<!X)` | no | lookbehind; restrictions in §8 |

- `()` and `(|)` are valid empty capturing groups.
- `(?:)`, `(?)` and `(?-)` are valid and match empty.
- `groupCount()` counts capturing groups only. `/(a)(?:b)(?<n>c)(?=(d))/` has 3.
- Not supported (all fail with "Unknown inline modifier" at index 2):
  - `(?P<n>…)`;
  - `(?'n'…)`;
  - `(?#comment)`;
  - conditionals;
  - `(?l)`, so LITERAL has no inline form.
- `(?<` followed by `=` or `!` is lookbehind. Followed by anything else, it is
  a named group.

### 7.2 Group names

- A name is an ASCII letter followed by ASCII letters or digits:
  - `(?<aB9>x)` and `(?<A>x)` are fine;
  - `(?<a_b>x)` and `(?<a-b>x)` give "named capturing group is missing trailing
    '>'" at the `_`/`-`;
  - `(?<1a>x)`, `(?<>x)` and `(?<é>x)` give "capturing group name does not
    start with a Latin letter".
- A duplicate name is "Named capturing group <a> is already defined".
- Names are case-sensitive.

### 7.3 Numeric back references

- `\1`…`\9` are always back references, even if the group does not exist yet
  or ever. This is not a compile error; such a reference **never matches**:
  - `/\1/` matches nothing;
  - `/(a)\2/` matches nothing;
  - `/\1(a)/` matches nothing (forward reference);
  - `/(a\1)/` matches nothing (reference to an unfinished group).
- A multi-digit reference takes further digits only while the resulting number
  is ≤ the number of groups **opened so far**. Otherwise the digit is a
  literal:
  - `/(a)\10/` = group 1 then literal `0` (matches `aa0`);
  - `/(a)\11/` = group 1 then `1`;
  - with 10 groups, `\10` is group 10 (matches `abcdefghijj`) and `\11` is group
    1 followed by `1`.
- `\0` starts an octal escape, never a back reference.
- A back reference to a group that did not participate fails:
  - `/(a)?\1/` on `b` matches nothing;
  - `/(a)?b\1/` likewise.

  A group that matched in an earlier iteration keeps that value
  (`/(?:(a)|x)*\1/` on `axa` → `0-3`).
- Under `i`, back references compare ASCII case-insensitively (`(a)\1/i`
  matches `aA`). Under `iu` they compare Unicode case-insensitively
  (`(é)\1/iu` matches `éÉ`, but `(é)\1/i` does not).
- `\k<name>` refers to a named group defined **earlier** in the pattern.
  Otherwise it is the compile error "named capturing group <b> does not exist".

---

## 8. Lookbehind restrictions (probed: p02_errors, p02b_errors, p15_lb, p16_lb2)

The JDK requires each lookbehind to have an "obvious maximum length".
Otherwise compiling fails with "Look-behind group does not have an obvious
maximum length". The index points at the closing `)` of the offending construct
or at the quantifier.

Accepted:
- Any fixed or bounded sequence: `(?<=ab|c{2,3}|d?)e`, `(?<=a(?=b)c)d`, nested
  lookarounds, `(?<=\b)`, `(?<=\R)`, `(?<=\X)`.
- An **unbounded quantifier on a single-character atom**: literal, escape,
  class, `.`, `\p{…}`, `\X`, or a group whose whole content is one such atom.
  Examples: `(?<=a+)`, `(?<=a*)`, `(?<=a{1,})`, `(?<=a++)`, `(?<=x*?)`,
  `(?<=.*)`, `(?<=a.*b)`, `(?<=[ab]+)`, `(?<=\p{L}+)`, `(?<=\w*\d)`,
  `(?<=(?:a)*)`, `(?<=(?:[ab])*)`, `(?<=(a)*)`, `(?<=(a){1,})`, `(?<=(?>a)*)`,
  `(?<=\X*)`, `(?<=a{0,2147483647})`.
- An alternation whose branches are accepted forms: `(?<=a|b+)`, `(?<=(?:a+|b))`.
- `?` on any group: `(?<=(?:ab?)?)`, `(?<=(?:a|bc)?)`.
- Bounded repetition of a group whose content has a fixed length and no
  alternation: `(?<=(?:ab){2})`, `(?<=(?:ab){1,3})`, `(?<=(?:(?:ab){2}){2})`,
  `(?<=(?:a){1,3})`.

Rejected:
- An unbounded quantifier on a multi-character group or an alternation group:
  `(?<=(ab)*)`, `(?<=(?:ab)+)`, `(?<=x(?:ab)+)`, `(?<=(?:ab){1,})`,
  `(?<=(a|b)*)`, `(?<=(?:a|b)*)`, `(?<=(?:a|b)+?)`, `(?<=(?:a|b){2,})`,
  `(?<=(a|bc)+)`, `(?<=(a+)+)`, `(?<=(?:a{2})*)`.
- Any quantifier other than `?` on a group whose content has variable length
  or alternation, even when bounded: `(?<=(?:a|b){2})`, `(?<=(?:a|b){1,3})`,
  `(?<=(?:a|bc){0,5})`, `(?<=(?:ab?){2})`, `(?<=(?:ab?){1,3})`,
  `(?<=(?:a*){2})`, `(?<=(?:a+){2})`, `(?<=(?:a+b){2})`.
- `\R*`.
- **Any back reference inside a lookbehind**: `(?<=\1)(a)`, `(a)(?<=\1)`,
  `(?<=(a)(?:b|\1))`, `(?<=(?<n>a)\k<n>)`.

Lookbehind matching semantics, including surrogate quirks: matching.md §9.

---

## 9. Flags and inline flags (probed: p09_quant_groups, p11_api, p12_api2, p13_api3, p14_misc)

### 9.1 Inline flag letters

- `(?…)` accepts `i d m s u x U`, and also **`c`**, which the doc does not
  list.
- Letters after `-` are turned off.
- An unknown letter is "Unknown inline modifier", with the index at that
  letter: `(?z)` idx 2, `(?i-z)` idx 4.

### 9.2 Scope

- `(?f)` applies from that point to the end of the **enclosing group**,
  including later alternatives of the same group:
  - `/(?i)a|b/` matches `A` and `B`;
  - `/a|(?i)b/` matches `B` but not `A`;
  - `/(a(?i)b|c)/` matches `aB` and `C`;
  - `/((?i)a)b/` matches `Ab` but not `AB`.
- `(?f:X)` applies inside X only.
- `(?-i)` cancels a literal's `i` flag: `/(?-i)a/i` does not match `A`.

### 9.3 `Pattern.flags()`

`flags()` reports the literal's flags, **plus inline flags in effect at the end
of the top-level pattern**:
- `/(?i)a/` → 2;
- `/a(?i)b/` → 2;
- `/(?i)a(?-i)b/` → 0;
- `/(?i)a|(?m)b/` → 10;
- `/(?x) (?i)a/` → 6;
- `/(?d)a/` → 1;
- `/(?c)a/` → 128;
- `/(?u)a/` → 64;
- `/(?U)a/` → 320;
- `/(?i)/` → 2;
- `/(?s)a/i` → 34;
- `/(?-i)/i` → 0.

Flags set inside a group are not reported: `/(?i:a)/` → 0, `/((?i)a)/` → 0.

`U` always adds UNICODE_CASE (64) to the reported value: `/a/U.flags()` = 320.

### 9.4 Meaning of each flag

- `i`: ASCII-only case-insensitivity, unless `u` is also set (matching.md §5).
  `U` implies `u`.
- `u` alone has no visible effect.
- `m`: see matching.md §4.
- `s`: `.` matches every character.
- `(?d)` (UNIX_LINES): only `\n` is a line terminator for `.`, `^`, `$` and `\Z`.
  `\R` is unaffected.
- `U`: Unicode semantics for `\w \d \s \b` and the POSIX classes (§3, §4).
- `x` (COMMENTS):
  - The ignored whitespace is exactly ` \t\n\u000B\f\r`. NBSP, U+0085 and U+2028
    are **not** ignored (probed).
  - `#` starts a comment to the end of the line. In Painless the literal has no
    newline, so the comment runs to the end of the pattern:
    `/a #b/x` = `a`.
  - Whitespace is also ignored inside classes, inside `{…}` after a digit,
    between `\p` and `{` (`\p {L}`/x = `\p{L}`), and between `(` and `?` or
    `?` and `:` (`( ?:a)`/x and `(? :a)`/x are non-capturing groups).
  - Escaped whitespace (`\ `) and `\#` are literals.
  - Whitespace inside `\Q…\E` is kept (`/\Q a \E/x` matches `" a "`).
- `l` (LITERAL): the whole pattern is literal text.
  - `/(a/l`, `/*/l`, `/\y/l` and `/[/li` compile, and `/\Q\E/l` matches the
    4-character text `\Q\E`.
  - `i` still applies (`/a/il` matches `A`); `x` is ignored (`/a.b/lx` matches
    only `a.b`).
  - Not probed: whether `u` and `c` still apply under `l`.
- `c` (CANON_EQ) is in matching.md §10. Note: **`(?c)` is accepted and shows in
  `flags()` but has no observable effect on matching** (`/(?c)a\u030A/` does
  not match `å`).

---

## 10. Long tail and open items

- `\N{name}`:
  - Unicode character names, matched case-insensitively.
  - `\N{U+0041}` is rejected ("Unknown character name [U+0041]").
  - Not probed: name aliases and named sequences.
- `\X`, `\b{g}`: UAX #29 extended grapheme clusters for the samples in §3.
  Full conformance to the Unicode version bundled with JDK 27 is not probed.
  The JDK 27 Unicode version itself is unknown (not probed).
- Property tables (scripts, blocks, categories) follow the JDK's Unicode
  version. A port must pin the same Unicode version for exact parity.
- `\p{javaMirrored}`: accepted; membership not sampled (no mirrored character
  in the candidate set).
