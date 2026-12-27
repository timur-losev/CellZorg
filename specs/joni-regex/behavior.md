# Grok's regular expressions: the behaviour of the engine Elasticsearch embeds

Method: **black-box**. Elasticsearch 9.6.0's grok (`libs/grok`) compiles its
expanded patterns with an embedded Oniguruma-style engine (Joni). That
engine's source is not in this repository's mirror and was not read. Its
behaviour was observed on the 9.6.0 reference node, through the ingest grok
processor: `probes/gprobe.py` runs a pattern over texts with
`_ingest/pipeline/_simulate` and prints the captured fields or the error.

| Probe | Cases | Output |
|---|---|---|
| syntax and matching | `probes/g1_cases.py` | `probes/g1-es.txt` |
| grok: types, bank, options, errors | `probes/g2_cases.py` | `probes/g2-es.txt` |
| name order, escapes, case folding, captures | `probes/g3_cases.py` | `probes/g3-es.txt` |
| two-name field order | `probes/g4_cases.py` | `probes/g4-es.txt` |
| one field under several group names | `probes/g5_cases.py` | `probes/g5-es.txt` |
| compile warnings of escapes | `probes/escprobe.py` | §8 |
| exception classes of compile errors | `probes/errclass.txt` | §9 |

Only named groups are visible through grok. A probe wraps what it measures
in `(?<m>…)`. What grok itself does (the `%{…}` expansion, the pattern
bank, the typed captures, the processor) is triple-licensed code and ported
directly (`crates/es-rest/src/grok.rs`). It is described here only where it
shows the engine.

The engine written from this spec is `crates/cr-java-regex/src/onig.rs`.

---

## 1. Matching

- A search finds the leftmost match, trying alternatives and repetitions in
  the usual backtracking order: `(?:a|ab)(?:c|bcd)` over `abcd` gives
  `abcd`.
- A group inside a repetition keeps its last iteration: `(?:(?<m>[a-z]))+`
  over `abc` gives `m = c`.
  - A group of an earlier iteration that the last one did not take part in
    keeps its value: `(?:(?<m>a)|(?<n>b))+` over `ab` gives `m = a, n = b`.
- A group that did not take part is not captured: `(?<m>a)?(?<n>b)` over
  `b` gives only `n`.
- An empty match is a match: `(?<a>x*)` over `yyy` gives `a = ""`.
- Text is matched code point by code point. Non-BMP characters are single
  characters (`a.b` matches `a😀b`).

## 2. Anchors and the dot

Only `\n` ends a line:
- `\r`, `\u0085`, `\u2028`, `\u2029`, `\v` and `\f` are ordinary
  characters;
- `\r\n` is not a line end for `$`: `c$` does not match `c\r\n`.

| Token | Matches |
|---|---|
| `^` | at the start, or after a `\n` that is not the last character of the text (`\n^` does not match `"\n"`; `(?:^\|x)$` does not match `"a\n"`) |
| `$` | at the end, or before any `\n` (`^b$` matches the middle line of `a\nb\nc`) |
| `\A` | at the start only |
| `\z` | at the end only |
| `\Z` | at the end, or before a `\n` that is the last character (`b\Z` matches `b\n`, not `b\n\n` or `b\r\n`) |
| `\G` | where the search started (the start of the text, for grok) |
| `.` | any character but `\n`; any character under `(?m)` |

`(?m)` is the dot-all option. `(?s)` is not an option: it fails with
`undefined group option`.

## 3. Classes

### 3.1 Shorthands

The shorthands are ASCII unless the `u` option is on:

| Shorthand | Default | Under `(?u)` |
|---|---|---|
| `\w` | `[A-Za-z0-9_]` | Unicode word characters (`é` matches) |
| `\d` | `[0-9]` | Unicode decimal digits (`٣` matches) |
| `\s` | `[\t\n\v\f\r ]` | (not probed) |
| `\b`, `\B` | the boundary of Unicode word characters, even though `\w` is ASCII: `a\b` does not match `aé` (`a\B` does), and `\b\w+\b` over `éa b` gives `b` | the same |

- `\h` is `[0-9A-Fa-f]` and `\H` its complement.
- `\W`, `\D`, `\S` are the complements of `\w`, `\d`, `\s`.
- `\R` is a line break: `\r\n`, or one of `\n \v \f \r \u0085 \u2028
  \u2029`.
- `\X` (an extended grapheme cluster) is recognized; the engine here
  refuses it as not supported.
- `\b` does not match in an empty text.

### 3.2 POSIX brackets

POSIX brackets are Unicode unless the `a` option is on (`(?a)[[:alpha:]]`
is ASCII):

| Bracket | Members |
|---|---|
| `alpha` | Unicode alphabetic (`é`, `ª`) |
| `alnum` | alphabetic and decimal digits |
| `digit` | decimal digits (`٣`) |
| `upper`, `lower` | Uppercase and Lowercase |
| `space` | White_Space (`\u00a0`) |
| `blank` | space separators and `\t` (`\u00a0`, `\u2003`; not `\n`) |
| `punct` | punctuation and ASCII symbols (`$ + < = > ^ \` \| ~`), `« » ¿` |
| `word` | `\w` in its Unicode sense |
| `xdigit` | `[0-9A-Fa-f]` |
| `cntrl` | Cc (including `\u0085`) |
| `print`, `graph` | printable, with and without the space |
| `ascii` | U+0000–U+007F |

- `[:^alpha:]` is the complement of a bracket.
- An unknown name fails: `invalid POSIX bracket type`.
- `[:alpha:]` outside a class is a class of its characters.

### 3.3 Properties

- `\p{Name}`, `\p{^Name}` (complement) and `\P{Name}` (complement).
  - Names seen working: general categories (`L`, `Lu`), scripts (`Greek`),
    POSIX names (`Alpha`, `Word`).
  - Others fail: `invalid character property name <IsAlpha>`, and likewise
    for `<Foo>`.
  - An unclosed `\p{L` fails naming what was read (`<L>`); `\p{)` names
    `<>`.
- Without `{`, `\p` is the letter `p`: `\pL` matches `pL`.

### 3.4 Bracket expressions

- `]` right after `[` or `[^` is a member. A `-` first or last is a member.
- Classes nest: `[a[bc]]`. `&&` intersects: `[a-z&&[^c]]`. An empty side
  makes the intersection empty: `[&&a]` and `[a&&]` match nothing.
- Under `(?i)` the members fold before a negation: `(?i)[^a]` does not
  match `A`.

Errors:

| Pattern | Message |
|---|---|
| `[`, `[a`, `[[:alpha:` | `premature end of char-class` |
| `[]`, `[^]` | `empty char-class` |
| `[z-a]`, `[b-a]` | `empty range in char class` |
| `[a-\d]` | `char-class value at end of range` |
| `[\w-z]` | `unmatched range specifier in char-class` |

## 4. Escapes

- `\t \n \r \f \v \a \e`: their control characters.
- Control and meta: `\cA` and `\C-b` are controls; `\M-a` is the character
  plus 0x80.
- `\xHH`: up to two hex digits. With none, it is U+0000 (`\xZ` matches
  `\0Z`).
- `\x{H…}`: a code point.
  - Above 0x7FFFFFFF it fails: `too big wide-char value`.
  - Above 0x10FFFF it is accepted but matches nothing a text can hold.
    The engine here refuses it as not supported.
  - `\x{` without a hex digit is the letter `x`, followed by `{` as text.
- Octal: `\0`, `\07`, `\101`. A value above 0377 fails: `too big number`
  (`\400`, `\777`).
  - `\0101` is `\010` followed by `1`.
- `\1`–`\9`: back-references (§6).
- Other letters escape to themselves: `\u0042` is `u0042`, `\o{101}` is
  `o` repeated 101 times. The same holds for `\q \y \Y \j \i \I \l \L \Q
  \E \N \O`. `\Q…\E` quotes nothing.
- `\K` matches the empty string; it does not change a named group.
- A pattern ending in `\` fails: `end pattern at escape`.

## 5. Quantifiers

| Quantifier | Meaning |
|---|---|
| `*`, `+`, `?` | greedy |
| `*?`, `+?`, `??` | lazy |
| `*+`, `++`, `?+` | possessive |
| `{n}`, `{n,}`, `{,m}` (`{0,m}`), `{n,m}` | greedy interval |
| an interval followed by `?` | lazy |

- An interval followed by `+` is not possessive. The `+` repeats it again:
  `a{1,2}+a` matches `aa` and `aaa`.
- Quantifiers stack: `a**`, `a+*`, `a{1,2}{2}` (four `a`s of `aaaaa`).
- A malformed interval is text: `a{,}`, `a{x}` and `a{1` match themselves.

Errors:

| Pattern | Message |
|---|---|
| a quantifier with nothing to repeat (`*a`, `a\|*`, `(+)`, `{1}` first) | `target of repeat operator is not specified` |
| `a{2,1}` | `upper is smaller than lower in repeat range` |
| a bound above 100000 (`a{100001}`, `a{2147483648}`) | `too big number for repeat range` |

## 6. Groups

| Construct | Meaning |
|---|---|
| `(?<name>…)`, `(?'name'…)` | named group |
| `(…)` | numbered group: it captures only when the pattern has no named group |
| `(?:…)` | non-capturing group |
| `(?>…)` | atomic group |
| `(?=…)`, `(?!…)` | lookahead |
| `(?<=…)`, `(?<!…)` | lookbehind |
| `(?#…)` | comment |

Group names:
- A name is any text up to `>` that does not start with a digit: `m-x`,
  `m.x`, `m:x` and `m x` are names.
  - `(?<1a>…)` fails: `invalid group name <1a>`.
  - `(?<>…)` fails: `group name is empty`.
- A name may be given to several groups. Grok's field order is the names'
  order of first definition, each name's groups in order:
  `%{WORD:v} %{INT:v} %{WORD:v}` over `x 1 y` gives `v = [x, y, 1]`.
  (The order of the fields in the document is the source map's own.)

Back-references:
- `\k<name>` and `\k'name'` match what the name's group matched. With
  several groups of that name, any one that took part may match:
  `(?<x>a)(?<x>b)\k<x>` matches both `abb` and `aba`.
- `\k<y>` for a name never defined fails: `undefined name <y> reference`.
- In a pattern with named groups, a number fails: `numbered backref/call
  is not allowed. (use name)`. This covers `\1`, `\8`, `\k<1>`, `\k<-1>`
  and `(?(1)…)`.
- Without named groups, `(a)\1` matches `aa`.

Lookbehind:
- Each top-level alternative of a lookbehind must have a fixed length; the
  alternatives may differ (`(?<=ab|c)`).
- A repetition of variable length, or a nested alternation whose branches
  differ in length, fails: `invalid pattern in look-behind`.
  - Failing examples: `(?<=a+)`, `(?<=a*)`, `(?<=a(?:b|cd))`.
  - Allowed: `(?<=a{2})`, captures inside, `\b` inside.

Options:
- `(?imx-imx)` sets options to the end of the enclosing group;
  `(?imx-imx:…)` sets them for its body.
  - `i`: case-insensitive.
  - `m`: dot-all.
  - `x`: extended (white space and `#` comments ignored).
  - `a`: ASCII classes.
  - `u`: Unicode classes.
  - `d`: accepted, no effect seen.
- `(?-)` and `(?i-)` are accepted. Any other letter fails: `undefined group
  option` (`(?s)`, `(?z)`, `(?Q)`, `(?P<m>…)`).
- Case-insensitive matching uses Unicode case folding:
  - simple folds: `(?i)k` matches `K` and the Kelvin sign, `(?i)Σ`
    matches `ς` and `σ`, `(?i)Ａ` matches `ａ`;
  - multi-character folds: `(?i)ß` matches `ss`, `SS` and `ẞ`, `(?i)ss`
    matches `ß`, `(?i)ﬆ` matches `st`. **The engine here folds single
    characters only** (DIVERGENCES).

Constructs recognized but not supported here (explicit errors):

| Construct | Meaning |
|---|---|
| `(?~…)` | absent operator |
| `(?(<name>)yes\|no)` | conditional |
| `\g<name>` | subexpression call |
| `\k<name+level>` | back-reference with a level |

Group syntax errors:

| Pattern | Message |
|---|---|
| `(?<m>a`, `(?<m>\)` | `end pattern with unmatched parenthesis` |
| `)`, `(?<m>a))` | `unmatched close parenthesis` |
| `(?` at the end | `end pattern in group` |

- A group name that begins with a digit is `invalid group name <name>`
  (a `value_exception`); when the name's closing `>` is the last character
  of the pattern, the message includes it: `(?<2>)` gives `<2>`, `(?<2>`
  gives `<2>>`, `(?<2` gives `<2>` (probes/errclass.txt).

## 7. Through grok

- Grok's error for an expression that does not compile is a
  `parse_exception` on `patterns`: `Invalid regex pattern found in:
  [<patterns, comma-separated>]. <message>`.
- The time limit (`ingest.grok.watchdog.max_execution_time`, 1s) fails a
  match with `grok pattern matching was interrupted after [<ms>] ms`.
- Typed captures convert after the match:
  - a value that does not parse fails the document with
    `number_format_exception` `For input string: "<text>"`;
  - `boolean` is true for `true` in any case.

## 8. Warnings

The engine reports some constructs as warnings, not errors: the pattern
compiles, and the construct matches its letter. Grok in the ingest
processor only logs them. A runtime field script's `grok(...)` refuses a
pattern with any (`error compiling grok pattern [<pattern>]: emitted
warnings: [<warnings>]`), which is how `probes/escprobe.py` observes them:
it compiles `\c` and `[\c]` for every printable ASCII character `c`.

- `Unknown escape \c is ignored`, for an ASCII letter that no escape
  takes:
  - outside a bracket expression, every letter but
    `A B C D G H K M Q R S W X Z a b c d e f g h k n r s t u v w x z`
    (and `p`, `P` below), so `\E \F \I \J \L \N \O \T \U \V \Y \i \j \l
    \m \o \q \y`;
  - inside one, every letter but `C D H M S W a b c d e f h n r s t u v
    w x` (and `p`, `P`): the anchors `\A \B \G \Z \z`, `\K \Q \R \X`,
    `\g \k` warn there too.
- `invalid Unicode Property \p: /<pattern>/` (or `\P`), for `\p` or `\P`
  not followed by `{`, naming the whole pattern between slashes.
- Digits, punctuation and other characters give no warning.
- `character class has '-' without escape`, seen for `[a-b-c]`, `[--]`,
  `[--b]`, `[%--a]` and `[a-z--]` (but not `[-a]`, `[-]`, `[a-]`,
  `[a-b-]`). Not modeled: the rule behind these cases is not established.

## 9. Exception classes

A runtime field script's `grok(...)` shows the class of the engine's
exception under its own `illegal_argument_exception` (`error compiling
grok pattern [<pattern>]: <message>`); the ingest processor shows only the
message. `probes/errclass.txt` lists each pattern with the chain.

- `value_exception`: `empty range in char class`, `invalid group name
  <…>`, `group name is empty`, `undefined name <…> reference`, `numbered
  backref/call is not allowed. (use name)`, `invalid backref number/name`,
  `too big wide-char value`, `unmatched range specifier in char-class`,
  `upper is smaller than lower in repeat range`, and `too big number for
  repeat range` for the upper bound of `{n,m}` (`a{1,99999999}`).
- `character_property_exception`: `invalid character property name <…>`.
- `syntax_exception`: the others, among them `too big number for repeat
  range` for the lower or only bound (`a{99999999}`).
