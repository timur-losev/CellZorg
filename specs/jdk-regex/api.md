# JDK regular expressions as seen from Painless: the whitelisted API

Method: **clean-room, black-box**. Provenance and notation are as in
`syntax.md`. Sources:
- the Java SE 25 Javadoc, marked **(doc)**;
- probes on the Elasticsearch 9.6.0 reference node (OpenJDK 27.0.1.1), marked
  **(probed)**;
- for the Painless augmentations, the behaviour of
  `modules/lang-painless/.../api/Augmentation.java`, read as triple-licensed
  material under the AGPL election.

Probe files: `probes/p11_api.txt`, `p12_api2.txt`, `p13_api3.txt`,
`p14_painless.txt`, `p18_surr.txt`, `p21_limit.txt`.

Exceptions below are written the way `Throwable.toString()` renders them in
Painless: `java.lang.IllegalStateException: No match found`. How an uncaught
exception appears in the `_execute` response is covered in errors.md §4.

---

## 1. What scripts can reach

Whitelisted (`java.util.regex.txt`, plus `java.lang.txt` for `CharSequence`):

- **Pattern:**
  - `asPredicate()`, `flags()`, `pattern()`, static `quote(String)`;
  - `matcher(CharSequence)`, `split(CharSequence)`,
    `split(CharSequence,int)` and `splitAsStream(CharSequence)`. These four are
    Painless augmentations that wrap the input in the regex read limit
    (errors.md §5);
  - `toString()`, inherited from Object.
- **Matcher:**
  - `end() end(int) find() find(int) group() group(int)`;
  - `namedGroup(String)` (augmentation);
  - `groupCount() hasAnchoringBounds() hasTransparentBounds() hitEnd()`;
  - `lookingAt() matches() pattern()`;
  - static `quoteReplacement(String)`;
  - `region(int,int) regionEnd() regionStart() replaceAll(String)
    replaceFirst(String) requireEnd() reset()`;
  - `start() start(int) useAnchoringBounds(boolean) usePattern(Pattern)
    useTransparentBounds(boolean)`;
  - `toString()`.
- **CharSequence** (so String, StringBuilder and the like), as augmentations:
  `replaceAll(Pattern, Function)` and `replaceFirst(Pattern, Function)`.
- **Operators:** `=~` (find) and `==~` (matches), with a Pattern on the right.

Not reachable (probed):
- `Pattern.compile`; `String.matches/split/replaceAll(String…)`.
- `Matcher.reset(CharSequence)`. The whitelist says this is deliberate: it
  would escape the read limit.
- `Matcher.results`, `appendReplacement`, `appendTail`, `toMatchResult`,
  `hasMatch`, `namedGroups`.
- `group(String)`, `start(String)`, `end(String)`. On a `def` receiver these
  resolve by arity to the `int` overloads and fail at runtime with a
  WrongMethodTypeException. Example message: `cannot convert
  MethodHandle(Matcher,int)String to (Object,String)Object`.
- `Pattern.namedGroups`, `asMatchPredicate`, `splitWithDelimiters`, and the
  static `Pattern.matches`.

The error for a missing method:
- on a statically typed receiver, at compile time:
  `member method [java.util.regex.Pattern, namedGroups/0] not found`;
- on `def`, at runtime: `dynamic method [java.util.regex.Matcher, results/0]
  not found`.

---

## 2. Match operations and matcher state

### 2.1 The three operations

| method | behaviour |
|---|---|
| `find()` | Searches from the current position: the region start after creation or reset, else the end of the last successful match (§2.2). Returns whether a match was found. |
| `find(int start)` | **Resets the matcher, including the region, to the whole input**, then searches from `start`. `start` may equal the input length. `start < 0` or `start > length` throws `java.lang.IndexOutOfBoundsException: Illegal start index`. |
| `matches()` | The whole region must match. |
| `lookingAt()` | A prefix of the region must match. |

`find(int)` details (probed):
- `^` does **not** match at `start`: `/^a/.matcher('aa').find(1)` → false.
- `\G` **does** match at `start`.
- After `region(2,3)`, `find(0)` searches the whole input and leaves
  `regionStart()=0` and `regionEnd()=length`.

### 2.2 Position bookkeeping (probed)

- After a successful operation of any kind, the next `find()` starts at that
  match's end:
  - `/a/` on `aba`: `lookingAt()` (true, `0-1`), then `find()` → `2`;
  - `/a+/` on `aab`: `lookingAt()` (true, end 2), `matches()` (false), then
    `find()` → false. The search starts at 2 and finds no `a`.
- A failed `matches()` or `lookingAt()` with no earlier success leaves the
  position at the region start. `/a/` on `aba`: `matches()` false, then
  `find()` → true at 0.
- Once `find()` returns false, further `find()` calls keep returning false
  until `reset()`, `find(int)` or `region(…)`:
  - `/a/` on `ab`: true, false, false, false;
  - after `reset()`: true at 0.
- An empty match bumps the next start by one UTF-16 unit (matching.md §3).

### 2.3 Match state and its exceptions

- The match state (group positions) is set by a successful operation. A failed
  operation **clears** it.
- With no current match state, each of `group()`, `group(n)`, `start()`,
  `start(n)`, `end()`, `end(n)` and `namedGroup(…)` throws
  `java.lang.IllegalStateException: No match found`. The cases:
  - before any match;
  - after a failed match;
  - after `reset()`;
  - after `region(…)`.
- This check comes **before** the group-index check. `group(2)` on a
  one-group pattern before any match is still "No match found", and so is
  `namedGroup('z')` for an unknown name.

### 2.4 Group accessors

| call | result |
|---|---|
| `group()`, `group(0)` | matched text |
| `group(n)` | text of group n, `null` if the group did not participate, `""` if it matched empty |
| `start()`, `end()` | UTF-16 offsets of the match |
| `start(n)`, `end(n)` | group offsets, or `-1` if the group did not participate |
| `groupCount()` | number of capturing groups; works before any match; does not count group 0 |
| `namedGroup(name)` | `group(name)` under another name (Painless augmentation) |

Probed: `/(a)(b)?/` on `ac` → `group()`=`a`, `group(1)`=`a`, `group(2)`=null,
`start(2)`=-1, `end(2)`=-1, `groupCount()`=2.

Exceptions (probed):

| situation | exception |
|---|---|
| `n < 0` or `n > groupCount()` with a current match | `java.lang.IndexOutOfBoundsException: No group 2` (the number is echoed; also `No group -1`) |
| `namedGroup('z')` with no such name, with a current match | `java.lang.IllegalArgumentException: No group with name <z>` |
| `namedGroup(null)` with a current match | `java.lang.NullPointerException: Group name` |

The same messages apply to `start(n)` and `end(n)`.

---

## 3. `hitEnd()` and `requireEnd()` (probed: p13_api3)

Both are `false` before any match operation.

Doc meaning:
- `hitEnd()`: the last operation looked at the end of input (or region).
- `requireEnd()`: more input could turn the current match into a non-match.

Observed after one `find()`:

| pattern | input | found | hitEnd | requireEnd |
|---|---|---|---|---|
| `abc` | `ab` | false | true | false |
| `abc` | `abc` | true | **false** | false |
| `abc` | `xabcx` | true | false | false |
| `a+` | `aa` | true | true | false |
| `a+` | `aab` | true | false | false |
| `a+?` | `aa` | true | false | false |
| `a$` | `a` | true | true | true |
| `a$` | `a\n` | true | true | true |
| `a$`/m | `a` | true | true | true |
| `a\b` | `a` | true | true | true |
| `a\z` | `a` | true | true | **false** |
| `a\Z` | `a` | true | true | true |
| `a(?=b)` | `a` | false | true | false |
| `a(?!b)` | `a` | true | true | true |
| `(?<=a)b` | `ab` | true | false | false |
| `a\|ab` | `a` | true | false | false |
| `x` | empty | false | true | false |
| `a*` | `b` | true | false | false |
| `a{2}` | `a` | false | true | false |
| `a` | `ba` | true | false | false |
| `\w+$` | `ab` | true | true | true |

Other operations:
- `lookingAt()` of `ab` on `a` → false, hitEnd true.
- `matches()` of `a` on `ab` → false, hitEnd false, requireEnd false.
- `matches()` of `a$` on `a` → true, true, true.

The general rule, inferred:
- hitEnd is set when matching tried to read a character at or past the end.
- requireEnd is set when the match succeeded *because* an end-dependent
  assertion (`$`, `\Z`, `\b`, `(?!…)`) held at the end.
- A literal that fits exactly at the end does not count as reading past it.

Further `hitEnd`/`requireEnd` combinations (alternations, classes) are open.

---

## 4. `reset()` and `usePattern(Pattern)`

`reset()` (probed):
- It clears the match state and the search position.
- It sets the region back to the whole input.
- It **keeps** the anchoring and transparency settings. After
  `region(1,2); useAnchoringBounds(false); useTransparentBounds(true); reset()`:
  `regionStart()=0`, `regionEnd()=length`, `hasAnchoringBounds()=false`,
  `hasTransparentBounds()=true`.
- It does **not** reset the read-limit counter (errors.md §5).

`usePattern(p)` (probed):
- It switches the pattern and keeps the search position and region.
- It drops all group information:
  - `group()` returns `null` (no exception);
  - `group(1)` returns `null`;
  - `start(1)` returns -1;
  - `groupCount()` reflects the new pattern.
- `start()` still returns the old match start.
- Example: `/a(b)/` on `abab`, `find()` (0-2), then `usePattern(/b/)` gives
  `pattern()`=`b`, `groupCount()`=0, `group()`=null; the next `find()` is at 3.
- `usePattern(null)` throws
  `java.lang.IllegalArgumentException: Pattern cannot be null`.

---

## 5. `pattern()`, `toString()`, `flags()`

- `Matcher.pattern()` returns the same Pattern object.
- `Pattern.pattern()` and `Pattern.toString()` return the literal's body
  verbatim, without the slashes or flags. `/a\/b/` gives `a\/b`, and
  `/a b/x` gives `a b`.
- `Pattern.flags()`: syntax.md §9.3. Inline flags at top level are included.
- `Matcher.toString()` (probed) has the form
  `java.util.regex.Matcher[pattern=<pattern> region=<start>,<end> lastmatch=<text>]`.
  `<text>` is the last matched text, or empty when there is no current match.
  Probed sequence for `/a+/` on `xaay`:
  - fresh: `...[pattern=a+ region=0,4 lastmatch=]`;
  - after `find()`: `lastmatch=aa`;
  - after `region(1,2)`: `region=1,2 lastmatch=`;
  - after another `find()`: `lastmatch=a`;
  - after a failing `find()`: `lastmatch=`.

---

## 6. Regions and bounds (probed: p11_api)

### 6.1 `region(start, end)`

- It resets the matcher, then limits matching to [start, end). It returns the
  matcher.
- `regionStart()` and `regionEnd()` report the bounds.
- Exceptions, all `java.lang.IndexOutOfBoundsException`:

  | call (input length 4) | message |
  |---|---|
  | `region(-1,1)` | `start` |
  | `region(5,5)` | `start` |
  | `region(0,5)` | `end` |
  | `region(3,1)` | `start > end` |

### 6.2 Anchoring bounds (default on)

`^`, `$`, `\A`, `\Z` and `\z` treat the region bounds as input bounds:
- `/^a.*$/` with `region(1,3)` on `xaay` → `matches()` true, group `aa`.
- `/^a$/` on `xay` with `region(1,2)` → `find()` true. With
  `useAnchoringBounds(false)` (then `region(1,2)` again) → false.
- `/a$/` on `aa` with `region(0,1)` → true. Non-anchoring → false.
- `\z`, `\Z` and `\A` in `region(1,2)` of `aaa`: true when anchoring, false
  when not.

### 6.3 Transparent bounds (default off, i.e. opaque)

With opaque bounds, lookaround and `\b` cannot see outside the region; the
region ends act like input ends:
- `/\ba\b/` on `xay` with `region(1,2)` → true (opaque); transparent → false.
- `/(?<=x)a(?=y)/` on `xay` with `region(1,2)` → false (opaque); transparent →
  true.

### 6.4 Surrogates at region edges

matching.md §7:
- A region starting inside a pair sees a lone low surrogate.
- A region ending after a high surrogate cannot match that high surrogate.

---

## 7. Replacement: `Matcher.replaceAll(String)`, `replaceFirst(String)` (probed: p12_api2)

### 7.1 What the methods do

- Both **reset the matcher first, including the region**: a region set before
  is ignored. `/a/` on `banana` with `region(2,4)`: `replaceAll('x')` →
  `bxnxnx` and `replaceFirst('y')` → `bynana`.
- They then scan from 0 and replace each match, or only the first.
- They return the input unchanged when nothing matches. An invalid replacement
  string is **not** reported in that case: `/z/` with `$9` or `${q}` on `abc`
  returns `abc`.
- Afterwards the matcher holds the state of the scan:
  - after `replaceAll`, `find()` → false;
  - after `replaceFirst`, `group(1)` is the first match's group.
- Empty matches take part: `/x*/` on `abc` with `-` → `-a-b-c-`.
  More examples:
  - `/a*/` on `baaac` → `-b--c-`;
  - `/(?:)/` on `ab` → `-a-b-`;
  - `/\b/` on `ab cd` with `|` → `|ab| |cd|`;
  - `/😀?/` on `a😀b` → `-a--b-`, with no replacement inside the pair, because
    the match there is non-empty;
  - on empty input, `/a/` with `x` → empty.

### 7.2 Replacement-string syntax

The replacement string is read left to right:

- `\c` (backslash + any character) appends `c` literally:
  - `\$` → `$`;
  - `\\` → `\`;
  - `\q` → `q`.
- `$` + digits is a group reference:
  - The first digit is always taken.
  - Each following digit is appended while the number stays ≤ `groupCount()`.
    Otherwise the digit stays literal text.
  - With one group, `$12` → group 1 followed by `2`.
  - With 10 groups, `$11` → group 1 then `1`; `$100` → group 10 then `0`;
    `$10` → group 10.
  - With 11 groups, `$11` → group 11.
- `${name}` is a named group reference. `name` must start with an ASCII letter
  and contain only ASCII letters and digits.
- A group that did not participate appends nothing: `/(a)(b)?/` with `[$2]` on
  `a` → `[]`.
- `$0` is the whole match. `replaceFirst` of `/b/` with `$0$0` on `abc` →
  `abbc`.
- Everything else is literal.

### 7.3 Replacement errors

Thrown at the first match:

| replacement | exception |
|---|---|
| `$` at end | `java.lang.IllegalArgumentException: Illegal group reference: group index is missing` |
| `x\` (trailing backslash) | `java.lang.IllegalArgumentException: character to be escaped is missing` |
| `$a`, `$x`, `$-1` | `java.lang.IllegalArgumentException: Illegal group reference` |
| `$2` with fewer groups | `java.lang.IndexOutOfBoundsException: No group 2` |
| `${nope}` | `java.lang.IllegalArgumentException: No group with name {nope}` |
| `${x` and `${x_y}` | `java.lang.IllegalArgumentException: named capturing group is missing trailing '}'` |
| `${}` | `java.lang.IllegalArgumentException: named capturing group has 0 length name` |
| `${1}` and `${1x}` | `java.lang.IllegalArgumentException: capturing group name {1} starts with digit character` (and `{1x}`) |

### 7.4 `Matcher.quoteReplacement(s)` and `Pattern.quote(s)`

`Matcher.quoteReplacement(s)` puts a backslash before every `\` and `$`:
- `a$b\c` → `a\$b\\c`;
- `plain` → `plain`;
- empty → empty.

`Pattern.quote(s)` returns `\Q` + s + `\E`. Every `\E` inside s becomes
`\E\\E\Q`, which closes the quote, adds a literal `\E`, and reopens. Probed:

| input | output |
|---|---|
| `a.b` | `\Qa.b\E` |
| empty | `\Q\E` |
| `a\Eb` | `\Qa\E\\E\Qb\E` |
| `\E` | `\Q\E\\E\Q\E` |
| `\Q` | `\Q\Q\E` |
| `a\E\Eb` | `\Qa\E\\E\Q\E\\E\Qb\E` |

Scripts cannot compile the result (no `Pattern.compile`), so `quote` is only
useful as a string.

---

## 8. Splitting (probed: p12_api2, p13_api3)

### 8.1 `Pattern.split(input)` and `split(input, limit)`

Each element is the text between consecutive matches. Rules:

1. With no match at all, the result is `[input]`, including for empty input:
   `/,/.split('')` → `[""]` (length 1).
2. Otherwise:
   - A **non-empty** match at offset 0 produces a leading `""`.
   - A **zero-width** match at offset 0 produces no leading element.
   - `/(?=b)/.split('abab')` → `[a, ba, b]`;
   - `/b?/.split('abc')` → `[a, "", c]`;
   - `/x*/.split('abc')` → `[a, b, c]`;
   - `/\b/.split('ab cd')` → `[ab, " ", cd]`;
   - `/^/.split('ab')` → `[ab]`.
3. `limit > 0`: the pattern is applied at most `limit-1` times. The last
   element is the rest of the input, unsplit. Trailing empty strings are kept.
4. `limit == 0` (and `split(input)`): trailing empty strings are removed. If
   *every* element is empty, the result is an empty array:
   - `/,/.split(',')` → `[]`;
   - `/,/.split(',,')` → `[]`;
   - `/a/.split('a')` → `[]`;
   - `/a/.split('aa')` → `[]`.
5. `limit < 0`: all elements are kept, trailing empties included.

Probes on `boo:and:foo` (the doc's table, confirmed):

| pattern | limit | result |
|---|---|---|
| `:` | default | `[boo, and, foo]` |
| `o` | default | `[b, "", :and:f]` |
| `o` | 5 | `[b, "", :and:f, "", ""]` |
| `o` | -2 | `[b, "", :and:f, "", ""]` |
| `o` | 0 | `[b, "", :and:f]` |
| `:` | 2 | `[boo, and:foo]` |
| `:` | 1 | `[boo:and:foo]` |

Probes on `a,b,,` with `/,/`:

| limit | result |
|---|---|
| -1 | `[a, b, "", ""]` |
| 0 | `[a, b]` |
| 1 | `[a,b,,]` |
| 2 | `[a, "b,,"]` |
| 3 | `[a, b, ","]` |
| 4 | `[a, b, "", ""]` |
| 5 | `[a, b, "", ""]` |

More:
- `/,/.split(',a,,b,,')` → `["", a, "", b]`; with `-1` → `["", a, "", b, "", ""]`.
- `/,/.split(',', -1)` → `["", ""]`.
- `/,/.split(',,', 2)` → `["", ","]`.
- `/a/.split('aa', -1)` → `["", "", ""]`.
- `/(?:)/.split('')` → `[""]`.
- `/a/.split('ba')` → `[b]`.
- **Surrogates:** an empty pattern splits **inside** surrogate pairs, because
  empty matches step one UTF-16 unit (matching.md §3).
  - `/(?:)/.split('😀a')` → three 1-unit strings: `\uD83D`, `\uDE00`, `a`.
  - `/x?/.split('😀a', -1)` → 4 elements, of lengths 1, 1, 1, 0.
- The receiver may be any CharSequence: `/a/.split(new StringBuilder('banana'))`
  → `[b, n, n]`.

### 8.2 `Pattern.splitAsStream(input)`

The same elements as `split(input)` with limit 0, as a Stream, with **one
difference**: an empty input gives an **empty stream**, where `split` gives
`[""]`. Probed:
- `/,/.splitAsStream('a,b,,')` → `[a, b]`;
- `',a'` → `["", a]`;
- `/x*/` on `abc` → `[a, b, c]`;
- `''` → `[]`;
- `','` → `[]`;
- `/(?=b)/` on `bab` → `[ba, b]`;
- `/b/` on `bab` → `["", a]`.

---

## 9. Painless augmentations

### 9.1 `CharSequence.replaceAll(Pattern, Function)` and `replaceFirst(Pattern, Function)`

Behaviour, from the augmentation and confirmed by probes:

1. A Matcher is created over the receiver, wrapped in the read limit (errors.md
   §5).
2. If `find()` fails, the receiver's `toString()` is returned unchanged:
   `'banana'.replaceAll(/z/, m -> 'x')` → `banana`.
3. Otherwise, for each match (only the first, for `replaceFirst`):
   - The function is called with **the live Matcher**. It can call `group()`,
     `group(n)`, `namedGroup(...)`, `start()`, `end()` and so on.
   - The function's String result is inserted **literally**, as if passed
     through `Matcher.quoteReplacement`. `$` and `\` have no special meaning:
     `'banana'.replaceAll(/a/, m -> '$1\\')` → `b$1\n$1\n$1\`.
   - The text between matches, and after the last match, is copied unchanged.
4. Examples:
   - `'banana'.replaceAll(/a(n)?/, m -> m.group(1) == null ? '<'+m.group()+'>' : m.group(1).toUpperCase())`
     → `bNN<a>`;
   - `'banana'.replaceFirst(/a/, m -> m.start() + '/' + m.end())` → `b1/2nana`;
   - `'abc'.replaceAll(/x*/, m -> '[' + m.start() + ']')` → `[0]a[1]b[2]c[3]`;
   - `'k=v;a=b'.replaceAll(/(?<k>\w)=(?<v>\w)/, m -> m.namedGroup('v') + '=' + m.namedGroup('k'))`
     → `v=k;b=a`.
5. The receiver may be a StringBuilder: `sb.replaceAll(/a/, m -> 'o')` gives
   `bonono` as a String.
6. Errors:
   - The function returns `null`: NullPointerException with the message
     ``Cannot invoke "String.indexOf(int)" because "s" is null``. This is the
     JVM's helpful-NPE text from quoting the result.
   - The function returns a non-String (for example `1`): ClassCastException
     ``class java.lang.Integer cannot be cast to class java.lang.String
     (java.lang.Integer and java.lang.String are in module java.base of loader
     'bootstrap')``.
   - The function calls `m.find()` or `m.reset()`: the result in both probes
     was `java.lang.IllegalStateException: No match found`.
7. `replaceAll` with a search timeout installed polls for cancellation once per
   match (from the augmentation; not observable through `_execute`).

### 9.2 `Pattern.matcher`, `split`, `splitAsStream` augmentations

These behave as the JDK methods but wrap the input in the read limit. Each call
creates its own fresh counter.

### 9.3 `Matcher.namedGroup(String)`

`namedGroup(name)` is `group(name)` (§2.4).

### 9.4 `Pattern.asPredicate()`

This is the JDK method. It returns a Predicate equal to
`s -> matcher(s).find()`:
- `/b+/.asPredicate()`: `abc` → true, `xyz` → false, empty → false.
- **It is not wrapped in the read limit**:
  `/(a+)+b/.asPredicate().test('a' * 26)` returns false without a limit error
  (probed). The plain `=~` with the same input fails with the limit error.

---

## 10. Operators `=~` and `==~` (probed: p00_basics, p12_api2, p14_painless)

- `s =~ /p/` is `p.matcher(s).find()` through the limited `matcher`
  augmentation. `s ==~ /p/` is `.matches()`. The result is a boolean.
  - `'abc' =~ /b/` → true;
  - `'abc' ==~ /b/` → false;
  - `'abc' ==~ /a.c/` → true.
- The left operand is cast to String:
  - `def` holding a String works;
  - `def x = 12; x =~ /1/` → ClassCastException
    `cannot implicitly cast def [int] to java.lang.String`.
- A null String operand gives NullPointerException
  ``Cannot invoke "java.lang.CharSequence.length()" because "wrapped" is null``.
  The message comes from the limit wrapper; the text is the JVM's helpful-NPE
  wording. `/a/.matcher(null)` gives the same.
- The right operand must be a Pattern, statically or as `def` at runtime.
- Each use of the operator creates a fresh Matcher and a fresh read counter.
- Regex literals can be used in lambdas and passed as `Pattern` arguments to
  script functions.
