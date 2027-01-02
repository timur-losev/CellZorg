# JDK regular expressions as seen from Painless: errors and the regex limit

Method: **clean-room, black-box**. Provenance and notation are as in
`syntax.md`:
- No JDK source was read.
- JDK behaviour comes from the Java SE 25 Javadoc **(doc)** and from probes
  against the Elasticsearch 9.6.0 reference node running OpenJDK 27.0.1.1
  **(probed)**.
- The Painless-side behaviour (how errors are wrapped, the limit factor) was
  read from the triple-licensed `modules/lang-painless` and
  `server/.../common/text/ReadLimitedCharSequence.java` under the AGPL
  election. It is confirmed by probes.

Probe files: `probes/p02_errors.txt`, `p02b_errors.txt`, `p06_propnames.txt`,
`p15_lb.txt`, `p16_lb2.txt`, `p17_case.txt` (the `\Q` index part is in
`p17_qidx.txt`), `p00_basics.jsonl`, `p20_reads.txt`, `p20_readsb.txt`,
`p21_limit.txt`.

---

## 1. `PatternSyntaxException` message format

### 1.1 Shape (probed)

`getMessage()` is built from three parts:

```
<description>[ near index <index>]<SEP><pattern>[<SEP><caret line>]
```

- `<description>` is the short text: "Unclosed group", "Dangling meta
  character '*'", and so on (§2). Painless also exposes it on its own
  (§4).
- `" near index <index>"` is present only when index ≥ 0.
- `<SEP>` is the platform line separator. On the Windows reference node it is
  `\r\n`; a JVM on Linux would use `\n` (inferred, not probed).
  **Recommendation:** use `\n` in the port and record it in DIVERGENCES.md if
  the reference stays on Windows.
- `<pattern>` is the **original** pattern text exactly as written.
- The caret line is present only when 0 ≤ index < the pattern's length in UTF-16
  units. It consists of:
  - for each pattern character before position `index` (counted as a UTF-16
    position), a TAB if that character is a TAB, otherwise a space;
  - then `^`.

  Probed: pattern `\t\tb)`, index 2 → caret line `\t\t^`.

Examples, written with real line breaks:

```
Dangling meta character '*' near index 0
*a
^
```
```
Unclosed group near index 3
(ab
```
(no caret line, because index 3 = length 3)
```
Unmatched closing ')'
)
```
(index -1: no "near index" part and no caret line)

### 1.2 Index units

The index counts **code points** of the (rewritten, §1.3) pattern, not UTF-16
units. The caret line still counts UTF-16 positions, so it is misaligned after
a supplementary character.

| pattern | message head | caret line |
|---|---|---|
| `😀\y` | `Illegal/unsupported escape sequence near index 2` | 2 spaces |
| `😀😀*{` | `Illegal repetition near index 4` | |
| `😀😀\k<x>` | `named capturing group <x> does not exist near index 6` | |
| `😀a{2,1}` | `Illegal repetition range near index 6` | |
| `😀(` | `Unclosed group near index 2` | present, because 2 < UTF-16 length 3 |
| `😀[` | `Unclosed character class near index 1` | |

### 1.3 Index after `\Q…\E`

Indexes are computed on a rewritten pattern. In the rewrite:
- `\Q` and `\E` are removed.
- Every quoted character that is not an ASCII letter or digit gets a backslash
  in front.

The message still prints the original pattern.

| pattern | rewritten form | reported |
|---|---|---|
| `\Qab\E(` | `ab(` | `Unclosed group near index 3` |
| `\Qa(\E)` | `a\()` | `Unmatched closing ')' near index 2` |
| `\Qab\E[` | `ab[` | `Unclosed character class near index 2` |
| `\Qabc\E\y` | `abc\y` | `Illegal/unsupported escape sequence near index 4` |
| `[\Qa\E` | `[a` | `Unclosed character class near index 1` |
| `x\Qab\E*{` | `xab*{` | `Illegal repetition near index 5` |
| `[\Q]` | `[\]` | `Unclosed character class near index 2` |
| `[\Q\E]` | `[]` | `Unclosed character class near index 1` |

The rewrite is inferred from these indexes. Only the effect on indexes is
observable.

---

## 2. Catalogue of compile errors (probed)

In the table:
- "idx" is the reported index.
- "cp" means code-point positions in the (rewritten) pattern; `len` is its
  length in code points.
- A ✓ in "caret" means the caret line is present.

### 2.1 Groups and structure

| pattern | description | idx | rule |
|---|---|---|---|
| `(ab` | Unclosed group | 3 | len |
| `((a)` | Unclosed group | 4 | len |
| `a(?:b` | Unclosed group | 5 | len |
| `(?<n>a` | Unclosed group | 6 | len |
| `ab)` | Unmatched closing ')' | 1 ✓ | position of `)` minus 1 |
| `a)b(` | Unmatched closing ')' | 0 ✓ | position of `)` minus 1 |
| `(a))` | Unmatched closing ')' | 2 ✓ | position of `)` minus 1 |
| `)` | Unmatched closing ')' | -1 | position of `)` minus 1 |
| `(?` | Unknown inline modifier | 2 | len |
| `(?z)`, `(?P<a>x)`, `(?#c)`, `(?'a'x)`, `(?l)` | Unknown inline modifier | 2 ✓ | position of the bad letter |
| `(?i-z)` | Unknown inline modifier | 4 ✓ | position of the bad letter |

### 2.2 Quantifiers

| pattern | description | idx |
|---|---|---|
| `*a`, `+a`, `?a` | Dangling meta character '*' (resp. '+', '?') | 0 ✓ |
| `a\|*b` | Dangling meta character '*' | 2 ✓ |
| `(*a)` | Dangling meta character '*' | 1 ✓ |
| `a**` | Dangling meta character '*' | 2 ✓ |
| `a*+*` | Dangling meta character '*' | 3 ✓ |
| `a+?+` | Dangling meta character '+' | 3 ✓ |
| `a??*` | Dangling meta character '*' | 3 ✓ |
| `a{1}*` | Dangling meta character '*' | 4 ✓ |
| `(?i)*` | Dangling meta character '*' | 4 ✓ |
| `{` | Illegal repetition | 1 |
| `a{` | Illegal repetition | 2 |
| `a{,3}`, `a{x}`, `a{,}` | Illegal repetition | 2 ✓ |
| `a{ 2 }`/x | Illegal repetition | 2 ✓ |
| `a { 2}`/x | Illegal repetition | 3 ✓ |
| `\b{x}`, `\b{` | Illegal repetition | 3 |
| `a{1` | Unclosed counted closure | 3 |
| `a{1,` | Unclosed counted closure | 4 |
| `a{2,1}` | Illegal repetition range | 5 ✓ (the `}`) |
| `x{2147483648}`, `x{99999999999}` | Illegal repetition range | 11 ✓ (the digit at which the value exceeds 2^31−1) |

"Illegal repetition" points just after the `{`.

### 2.3 Character classes

| pattern | description | idx |
|---|---|---|
| `[`, `[a`, `[]`, `[^]`, `[[a]`, `[a&&[]]`, `[a#b]`/x | Unclosed character class | len − 1 (✓ when < UTF-16 length) |
| `[b-a]` | Illegal character range | 3 ✓ (the upper end) |
| `[a-\d]` | Illegal character range | 4 ✓ |
| `[a-\]]` | Illegal character range | 4 ✓ |
| `[&&]` | Bad class syntax | 2 ✓ |
| `[\b]`, `[\B]`, `[\A]`, `[\R]`, `[\X]`, `[\k<a>]`, `[\1]` | Illegal/unsupported escape sequence | 2 ✓ |
| `[\p{L}--\p{Lu}]` | Illegal/unsupported escape sequence | 9 ✓ |

### 2.4 Escapes

| pattern | description | idx |
|---|---|---|
| `\y`, `\i`, `\K`, `\L`, `\U`, `\E`, … | Illegal/unsupported escape sequence | 1 ✓ |
| `\g1` | Illegal/unsupported escape sequence | 1 ✓ |
| `\b{g` | Illegal/unsupported escape sequence | 4 |
| `\c\\` | Unescaped trailing backslash | 4 |
| `\x` | Illegal hexadecimal escape sequence | 2 |
| `\xg`, `\x{}`, `\x{-1}` | Illegal hexadecimal escape sequence | 2 ✓ |
| `\x1` | Illegal hexadecimal escape sequence | 3 |
| `\x{12` | Unclosed hexadecimal escape sequence | 5 |
| `\x{110000}`, `\x{FFFFFFFFF}` | Hexadecimal codepoint is too big | 8 ✓ |
| `\u12` | Illegal Unicode escape sequence | 4 |
| `\u12g4` | Illegal Unicode escape sequence | 4 ✓ |
| `\u+0041` | Illegal Unicode escape sequence | 2 ✓ |
| `\0`, `\08` | Illegal octal escape sequence | 2 |
| `\c` | Illegal control escape sequence | 1 ✓ |
| `\N` | Illegal character name escape sequence | 2 |
| `\N{FOO}` | Unknown character name [FOO] | 6 ✓ (the `}`) |
| `\N{}` | Unknown character name [] | 3 ✓ |
| `\N{U+0041}` | Unknown character name [U+0041] | 9 ✓ |
| `\N{LATIN SMALL LETTER A` | Unclosed character name escape sequence | 22 ✓ |
| `\k` | \k is not followed by '<' for named capturing group | 2 |
| `\k<`, `\k<1>`, `(?<1a>x)`, `(?<>x)`, `(?<é>x)` | capturing group name does not start with a Latin letter | 3 |
| `\k<a`, `(?<a`, `(?<a_b>x)`, `(?<a-b>x)` | named capturing group is missing trailing '>' | 4 |
| `\k<a>` | named capturing group <a> does not exist | 4 ✓ |
| `(?<a>x)\k<b>` | named capturing group <b> does not exist | 11 ✓ |
| `(?<a>x)(?<a>y)` | Named capturing group <a> is already defined | 11 ✓ (the `>`) |

### 2.5 Properties

| pattern | description | idx |
|---|---|---|
| `\p` | Unknown character property name {U+0000} (the description holds a NUL character between the braces) | 2 |
| `\p{` | Unclosed character family | 3 |
| `\p{L` | Unclosed character family | 4 |
| `\p{}` | Empty character family | 3 ✓ |
| `\pX` | Unknown character property name {X} | 2 ✓ |
| `\p{Foo}`, `\p{IsFoo}`, `\p{InFoo}`, `\p{lower}`, `\p{javaFoo}`, `\p{isalphabetic}`, … | Unknown character property name {<name>} | the `}` ✓ |
| `\p{script=Foo}`, `\p{block=Foo}`, `\p{gc=Foo}`, `\p{foo=Bar}`, `\p{gc=lu}` | Unknown Unicode property {name=<key>, value=<value>} | the `}` ✓ |

### 2.6 Lookbehind

| pattern | description | idx |
|---|---|---|
| `(?<=(a\|bc)+)d` | Look-behind group does not have an obvious maximum length | 10 ✓ |
| `(?<=(?:a\|b)*)c` | Look-behind group does not have an obvious maximum length | 11 ✓ |
| `(?<=(ab)*)d` | Look-behind group does not have an obvious maximum length | 8 ✓ |
| `(?<=\1)(a)` | Look-behind group does not have an obvious maximum length | 5 ✓ |
| `(a)(?<=\1)` | Look-behind group does not have an obvious maximum length | 8 ✓ |

For lookbehind the index is the **last character of the offending element**.
Probed cases:
- for a quantified group, the last character of the quantifier (`+`, `*`, the
  `}` of `{n,m}`, or the `?` of `+?`);
- `(?<=\R*)b` → 6, the `*`;
- for a back reference directly inside the lookbehind, its last character: the
  digit of `\1`, or the `>` of `\k<n>` (`(?<=(?<n>a)\k<n>)c` → 15);
- for a back reference nested in a group, the `)` that closes that group
  (`(?<=(a)(?:b|\1))c` → 14).

The acceptance rules are in syntax.md §8.

### 2.7 Patterns that compile although they look wrong

Things a port must **accept**:
- `/a{1}{2}/` and `/{1}a/`: syntax.md §6.2.
- `/[]a]/`, `/[a]]/`, `/a]/`, `/a}/`.
- `/[a&&]/`, `/[&&a]/`, `/[a&&&&b]/`.
- `/\1/`, `/\9/`, `/(a)\2/`.
- `/(?)/`, `/(?-)/`, `/()/`, `/(|)/`, `/|/`.
- `/(?c)/`, `/(?idmsuxU)/`.
- `/^*/`, `/$*/`, `/\b+/`, `/(?=a)*/`.
- `/\uD800/`, `/\0400/`.
- Every escape of a non-ASCII letter (`/\é/`).
- `/(?<=a+)b/` and the other accepted lookbehinds.
- `/[[:alpha:]]/`.
- `/\Q…/` without `\E`.
- Under `l` (LITERAL), anything at all.

### 2.8 CANON_EQ: too many combining marks (probed: p32_canon_complex)

Under CANON_EQ the JDK makes every ordering of the combining marks after a
character equivalent, and it refuses a pattern whose marks have too many
orderings. This was measured through ES's analysis components (pattern
tokenizer, pattern_replace char and token filters), which compile with
`Regex.compile` and report the refusal as:

```
400 illegal_argument_exception "Too complex regex pattern"
    caused_by out_of_memory_error "Pattern too complex"
```

The rule, as measured:
- The pattern is first put in canonical decomposition (NFD): a precomposed
  character counts as its decomposition (`probes/tables/nfd.tsv`).
  `U+01D6` followed by 11 marks is refused: it decomposes to `u` and two
  marks, 13 in all.
- The marks that count are the code points of general category **Mn**
  (non-spacing), whatever their combining class: 13 × U+0941 (Mn, class 0)
  are refused, 13 × U+1D165 (Mc, class 216), U+0903 (Mc) or U+20DD (Me) are
  not.
- The check applies to a run of Mn code points and the character before it.
  When a run starts the pattern, its first mark takes the role of that
  character.
- **13 or more** marks after the character: refused. 12 marks are accepted by
  the check: the JDK then builds all 12! orderings, and the 2 GB reference
  heap ran out (the node died). 11 marks compile.
- The refusal comes before syntax errors: the YAML suite's pattern has an
  unclosed `(?=` and gets the refusal.

Not probed (a wrong guess kills the reference node, so only cases with an
outcome either way of "refused" or "cheap" were tried): marks after an
escape or inside a character class, canonical reordering that moves a mark
of another category into a run, and Painless regex literals with the `c`
flag (Painless does not go through `Regex.compile`).

---

## 3. Errors outside the pattern compiler

- **Unknown flag letter after the literal:** this is a Painless parse error, not
  a regex error. `/a/g` gives
  `unexpected token ['g'] was expecting one of [{<EOF>, ';'}].` (syntax.md §0).
- **Regexes disabled:** when the setting is `script.painless.regex.enabled:
  false`, every regex literal fails at compile time with an
  IllegalStateException. The message:
  `Regexes are disabled. Set [script.painless.regex.enabled] to [true] in
  elasticsearch.yaml to allow them. Be careful though, regexes break out of
  Painless's protection against deep recursion and long loops.`
  This comes from the Painless source and was **not probed**; the reference
  node uses the default, `limited`.
- **Painless defect observed (not a regex rule):** a method call on a regex
  literal used directly as an operand of string concatenation fails to
  compile. `return 'x' + /a/.pattern();` gives a compile error caused by
  NullPointerException ``Cannot invoke "String.hashCode()" because "value2" is
  null``. Assigning to a variable first works: `def p = /a/; 'x' + p.pattern()`
  → `xa`. Whether to reproduce this is a project decision; if not, it belongs
  in DIVERGENCES.md.

---

## 4. How Painless reports regex errors (probed)

### 4.1 Compile time: a bad regex literal

Every pattern is a literal, compiled while the script compiles, including
literals in functions and lambdas. A malformed pattern therefore always fails
the **whole script at compile time**. It never fails at runtime, and dead code
gives no escape. Response: HTTP **400**.

```json
{
  "error": {
    "root_cause": [ { "type": "script_exception", "reason": "compile error",
        "script_stack": ["return 'abc' =~ /*a/;", "                 ^---- HERE"],
        "script": "return 'abc' =~ /*a/;", "lang": "painless",
        "position": { "offset": 17, "start": 0, "end": 21 } } ],
    "type": "script_exception", "reason": "compile error",
    "script_stack": [...same...], "script": "...", "lang": "painless",
    "position": { "offset": 17, "start": 0, "end": 21 },
    "caused_by": {
      "type": "illegal_argument_exception",
      "reason": "invalid regular expression: could not compile regex constant [*a] with flags []: Dangling meta character '*'",
      "caused_by": {
        "type": "pattern_syntax_exception",
        "reason": "Dangling meta character '*' near index 0\r\n*a\r\n^"
      }
    }
  },
  "status": 400
}
```

- The `illegal_argument_exception` reason is exactly
  `invalid regular expression: could not compile regex constant [<pattern>]
  with flags [<flag letters as written>]: <description>`. `<description>` is
  the short description without the index, pattern or caret.
- The `pattern_syntax_exception` reason is the full `getMessage()` of §1.
- `position.offset` = (UTF-16 offset of the literal's opening `/` in the
  script) + 1 + index. With index -1, it points at the `/` itself. Because the
  index counts code points (§1.2), the offset drifts after supplementary
  characters in the pattern.
- `script_stack`, `start` and `end` follow Painless's generic compile-error
  layout. That is out of scope here.

### 4.2 Runtime: Matcher API misuse and replacement errors

These raise ordinary exceptions (api.md). Uncaught, they produce:
- HTTP 400;
- `"type": "script_exception", "reason": "runtime error"`;
- a `script_stack` with JVM frames followed by the script excerpt;
- `caused_by` holding the Java exception, for example
  `{"type": "illegal_state_exception", "reason": "No match found"}`.

Scripts can catch them with `catch (Exception e)`.

---

## 5. The regex limit factor (probed: p00_basics, p20_reads, p21_limit)

### 5.1 Settings

From the Painless source, confirmed where observable:
- `script.painless.regex.enabled` (node scope): `limited` (default), `true` or
  `false`.
- `script.painless.regex.limit-factor` (node scope): integer, minimum 1,
  default **6**.
- **Observed on the reference node: factor 6.** Every limit error reports
  `limit factor: [6]` and a `char limit` equal to 6 × input length.
- With `enabled: true` no limit applies. With `limited`, the factor applies.

### 5.2 What is limited

- The limited entry points are:
  - `=~` and `==~`;
  - `Pattern.matcher(…)`, together with every Matcher operation on that
    matcher;
  - `Pattern.split(…)` (both overloads) and `Pattern.splitAsStream(…)`;
  - `CharSequence.replaceAll(Pattern, Function)` and
    `CharSequence.replaceFirst(Pattern, Function)`.
- Each such call wraps the input in a **read counter** with budget
  `factor × input.length()`, counting UTF-16 units of the whole input. A region
  does not shrink the budget.
- Every character the regex engine reads through the wrapper adds 1. When the
  count would exceed the budget, the read fails with the limit error.
- **The counter belongs to the wrapper, so it is per Matcher and never
  resets.** It accumulates across `find()`, `find(int)`, `reset()`,
  `region()`, `usePattern()`, `replaceAll()` and `replaceFirst()` on the same
  Matcher. Probed with `/a/` on `bbbbbbbbba` (budget 60):

  | operation repeated on one Matcher | fails on repetition |
  |---|---|
  | `reset(); while (find())` (10 reads each) | 7 |
  | `find(0)` | 7 |
  | `usePattern(/b+/); reset(); find()` | 7 |
  | `replaceAll('x')` | 4 (about 19–20 reads each: 10 for matching plus about 9 for copying the unmatched text) |
  | `replaceFirst('x')` | 4 |
  | `replaceAll('$0$0')` | 3 (group text appended by `$0` also counts) |
  | `matches()` (1 read) | no failure in 60 |

- A new `.matcher(…)` call, `=~`, `split` and so on starts a new counter.
  Example: 20 matchers each scanning `aaaa` succeed.
- **Not limited:** `Pattern.asPredicate()` (api.md §9.4), `Pattern.quote`,
  `Matcher.quoteReplacement`, `flags()`, `pattern()`.
- An empty input has budget 0, but operations that read nothing succeed:
  - `'' =~ /a/` → false;
  - `'' ==~ /a*/` → true;
  - `'' =~ /$/` → true.
- Reading matched text with `group()` / `start()` does not count. That is the
  probe-consistent assumption; it was not isolated.
- Unknown (not isolated): whether `split` copying its pieces counts.

### 5.3 The error

The exception is CircuitBreakingException, durability TRANSIENT. Message:

```
[scripting] Regular expression considered too many characters, pattern: [<pattern()>], limit factor: [<factor>], char limit: [<factor × length>], wrapped: [<text>], this limit can be changed by the [script.painless.regex.limit-factor] setting
```

- `<text>` is the whole input when its length ≤ 64. Otherwise it is the first
  61 UTF-16 units followed by `...`:
  - 64 `a`s are shown whole;
  - 65 `a`s are shown as 61 `a` plus `...`.
- Uncaught, it produces HTTP **400**:

```json
{
  "error": {
    "root_cause": [ { "type": "circuit_breaking_exception",
        "reason": "[scripting] Regular expression considered too many characters, pattern: [(a+)+b], limit factor: [6], char limit: [120], wrapped: [aaaaaaaaaaaaaaaaaaaa], this limit can be changed by the [script.painless.regex.limit-factor] setting",
        "bytes_wanted": 0, "bytes_limit": 0, "durability": "TRANSIENT" } ],
    "type": "script_exception", "reason": "runtime error",
    "script_stack": [ "<JVM frames>", "return params.s =~ /(a+)+b/;", "             ^---- HERE" ],
    "script": "return params.s =~ /(a+)+b/;", "lang": "painless",
    "position": { "offset": 13, "start": 0, "end": 28 },
    "caused_by": { "type": "circuit_breaking_exception", "reason": "...same...",
                   "bytes_wanted": 0, "bytes_limit": 0, "durability": "TRANSIENT" }
  },
  "status": 400
}
```

- Note that `root_cause` is the `circuit_breaking_exception` itself, not the
  `script_exception`.
- The `script_stack` starts with JVM frames, which a port cannot reproduce.
  Recommend a DIVERGENCES row that keeps only the script excerpt lines.
- The error is catchable in a script with `catch (Exception e)`.
  `e.getMessage()` is the message above.
- The same message appears for every limited entry point.

### 5.4 How many reads an operation costs (measured)

The budget makes the **engine's exact read count** observable. Exact parity
requires reproducing how often the JDK engine examines each input character.
That depends on its search strategy. The measurements below were taken with
the method of `probes/tools/p20_reads.py`:
- the input is padded;
- the operation runs inside a region that excludes the padding;
- it is repeated 6·j times on one Matcher;
- the smallest padding that avoids the error gives reads = (n + k) / j.

These figures are exact for this JDK.

| pattern | input (n) | op | reads |
|---|---|---|---|
| `a` | `a` (1) | find | 1 |
| `a` | `bbbba` (5) | find | 5 |
| `a` | `bbbb` (4) | find (no match) | 4 |
| `a` | `abababab` (8) | find all | 8 |
| `a` | `ab` (2) | matches / lookingAt | 1 / 1 |
| `ab` | `xxxxxxab` (8) | find | 8 |
| `abc` | `xxxxxxabc` (9) | find | 9 |
| `abc` | `x`×40 | find | 38 |
| `abcd` | `x`×40 | find | **10** |
| `abcde` | `x`×40 | find | **8** |
| `abcdefgh` | `x`×40 / `x`×80 | find | **5 / 10** |
| `abcdefgh` | `x`×32+`abcdefgh` | find | 12 |
| `abcd` | `abcx`×10 | find | 10 |
| `abcd` | `abcd`×10 | find all | 40 |
| `abcd`/u, `abcd`/m, `\Qabcd\E`, `\u00e9bcd` | `x`×40 | find | 10 |
| `abcd`/i, `(?i)abcd`, `(abcd)`, `abcd+` | `x`×40 | find | 37 |
| `abcd\|q` | `x`×40 | find | 80 |
| `\x{1F600}bcd` | `x`×40 | find | 81 |
| `abcd` | `x`×40 | matches / lookingAt | 1 / 1 |
| `a+` | `aaaa` / `aaaaaaaa` | find | 4 / 8 |
| `a+` | `aaab` | find | 4 |
| `a+b` | `aaab` | find | 5 |
| `a+b` | `aaaa` | find | 15 |
| `a*b`, `a*?b` | `aaaa` | find | 20 |
| `a*`, `a*?`, `a*+` | `aaaa` | matches | 4 |
| `.*` | `abcdefgh` | matches / find | 8 / 8 |
| `.*x` | `abcd` / `abcdefgh` | find | 30 / 108 (3 × Σ(n−i)) |
| `.*?x` | `abcd` | find | 20 |
| `a.*b` | `a`+`x`×10 / `a`×10 | find | 40 / 144 |
| `(a+)+b` | `a`×4 / `a`×8 | find | 25 / 113 |
| `(a*)*b` | `aaaa` | find | 36 |
| `(x+x+)+y` | `x`×8 | find | 252 |
| `(a\|b)*c`, `(?:a\|b)*c` | `abab` | find | 23 |
| `(a?){4}a{4}` | `aaaa` | find | 14 |
| `x*` | `abcd` | find all | 4 |
| `\b` | `ab cd` | find all | 10 |
| `\b\w+\b` | `ab cd` | find all | 14 |
| `^a` | `bbbb` | find | 1 |
| `^\w+$` | `abc def` | find | 4 |
| `a$` | `bbbb` | find | 4 |
| `(?i)a` | `bbba` | find | 4 |
| `[ab]` | `cccca` | find | 5 |
| `\d+` | `abc123` | find | 6 |
| `\d{3}` | `12a456` | find | 9 |
| `.` | `😀😀` (4 units) | find all | 4 |
| `.` | `😀` | matches | 2 |
| `\x{1F600}` | `ab😀` | find | 6 |
| `(?<=a)b` | `aab` | find | 4 |
| `a(?=b)` | `aab` | find | 4 |
| `a(?!b)` | `abac` | find all | 6 |
| `(?<!a)b` | `abcb` | find all | 6 |
| `(a)\1` | `xaa` | find | 4 |
| `a\|b\|c` | `xxc` | find | 9 |
| `cat\|dog` | `xxdog` | find | 8 |
| `\w+` | `abc def` | find all | 8 |
| `\s+` | `a  b` | find all | 5 |
| `[^,]+` | `a,b,c` | find all | 9 |
| `,` | `a,b,c` | find all | 5 |
| `a{2,3}` | `aaaa` | find all | 3 |
| `[a-z]+\d` | `abcdef` | find | 35 |
| `(ab)+` | `ababab` | find | 6 |
| `(?:ab)+c` | `ababab` | find | 15 |
| `(\w+)\s(\w+)` | `hello world` | find | 12 |
| `\w+@\w+` | `hello world foo@bar` (19) | find | 80 |
| `(\d{3})-(\d{4})` | `call 555-1234 now` (17) | find | 13 |

Observations a port can use:
1. **Scan cost.** An unanchored search whose pattern starts with a
   single-character element costs one read per rejected start position. A
   match of k characters typically adds k reads. A supplementary character
   costs 2 reads, one per unit.
2. **Literal-prefix skip search.** When the pattern starts with a
   case-sensitive literal run of ≥ 4 BMP characters, outside any group and not
   followed by a quantifier, a failing search reads only about n / (run length)
   characters. Examples: `abcd`, `abcdefgh`, `\Qabcd\E`, `\u00e9bcd`, and also
   with `u` or `m`. A port that reads every position here costs **more** than
   the JDK. It can then fail on inputs the JDK accepts, but only when the
   pattern's total cost is near the budget.
3. **Anchors.** `^` without `m`, and `matches()` / `lookingAt()`, try only the
   region start.
4. **Alternation.** Each alternative re-reads the character it tests. A
   search over `k` single-character alternatives costs about k reads per
   position.
5. **Backtracking.** Re-reads during backtracking count. Greedy `.*`
   followed by a failing tail costs about 3 reads per character per start
   position. Nested quantifiers grow polynomially, not exponentially: the JDK
   memoises.
6. **`\b`** reads both neighbours: 2 reads per position.
7. **Replacement copying.** `replaceAll` and `replaceFirst` also count one
   read per copied input character (unmatched text and `$g` expansions).

**Assessment.** An exact read-count clone is only possible by imitating the
JDK engine's search strategy in detail, including its skip search, memoisation
and re-read pattern. The table above is the observable contract. A practical
port can:
- count one read per character examination in its own engine; and
- add a DIVERGENCES.md row noting that the limit trips at different, though
  same-order-of-magnitude, thresholds.

The deciding cases are patterns whose cost is close to 6× the input, such as
`\w+@\w+` at about 4.2× in the table.

---

## 6. Open questions

1. The line separator in PatternSyntaxException messages on a Linux JVM. It is
   expected to be `\n`; only Windows was observed.
2. Whether every error index rule in §2 holds after `\Q…\E` and supplementary
   characters. Spot-checked only.
3. The exact read-count model behind §5.4: when the skip search applies, and
   the re-read counts of each construct.
4. Whether `split` / `splitAsStream` count the characters of the pieces they
   produce.
5. Whether the `wrapped: [...]` truncation can split a surrogate pair. It is
   expected to, since it cuts at 61 UTF-16 units; not probed.
