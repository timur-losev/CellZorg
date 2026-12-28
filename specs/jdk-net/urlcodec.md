# `URLDecoder.decode` and `URLEncoder.encode` with UTF-8: behavioural spec

Scope: the observable behaviour of

- `java.net.URLDecoder.decode(String s, Charset charset)` with
  `StandardCharsets.UTF_8`, and `decode(String s, String enc)` with `"UTF-8"`;
- `java.net.URLEncoder.encode(String s, Charset charset)` with
  `StandardCharsets.UTF_8`, and `encode(String s, String enc)` with `"UTF-8"`.

Elasticsearch 9.6.0 calls only the `Charset` overloads, always with
`StandardCharsets.UTF_8`:

| Call site (pinned sources, AGPL side) | Call |
|---|---|
| `plugins/mapper-annotated-text/.../AnnotatedTextFieldMapper.java` | `URLDecoder.decode(kv[0], UTF_8)` on each `&`-separated annotation value of `[text](value&value)` markup |
| `plugins/mapper-annotated-text/.../AnnotatedPassageFormatter.java` | `URLEncoder.encode(searchTerm, UTF_8)` and `URLEncoder.encode(token.value(), UTF_8)` when the highlighter writes annotations back |
| `modules/ingest-common/.../URLDecodeProcessor.java` | `URLDecoder.decode(value, UTF_8)`: the whole `urldecode` ingest processor |

## Pinned JDK

All observations are of the JDK bundled with the Elasticsearch 9.6.0
distribution, `sources/es-dist/elasticsearch-9.6.0/jdk`
(`JAVA_RUNTIME_VERSION="27.0.1.1+4-22"`, Windows x86_64). See `README.md`
for its full `release` file and `java -version` output. The distribution has
no `lib/src.zip`.

## Method and provenance

Method: **black-box observation plus public documentation**, written by a
research agent. Nothing here describes the internal structure of the JDK.

Sources consulted:

1. The observed behaviour of the pinned JDK, probed with its `jshell` and
   `java`. Every exact value below comes from a probe in `probes/`:
   `urlencode.jsh` / `urlencode.out.txt`, `urldecode.jsh` /
   `urldecode.out.txt`, and the plain-`java` probe `UrlNpe.java` /
   `urlnpe.out.txt`.
2. The public Java SE 25 API Javadoc of `java.net.URLDecoder` and
   `java.net.URLEncoder` on docs.oracle.com (class descriptions and every
   `decode` / `encode` method). The SE 27 text of `URLDecoder` was also read;
   it is identical in the parts quoted here.
3. The Unicode Standard, chapter 3 (Table 3-7 "Well-Formed UTF-8 Byte
   Sequences" and the "U+FFFD substitution of maximal subparts" practice), and
   RFC 3629, to write the reference models the probes check against.
4. To learn which calls Elasticsearch makes: the three files in the table
   above, of the pinned Elasticsearch sources (AGPL side of the triple
   licence).

No JDK source code was read, neither `src.zip` nor online.

Where Javadoc and observation disagree, or observation adds a rule the Javadoc
leaves to the implementation, this document says so; the observed behaviour
wins.

## Conventions

- Strings are written in double quotes. Every UTF-16 code unit outside
  U+0020..U+007E, and `"` and `\`, is written `\uXXXX`. So `"%\u00E9"` is the
  two units U+0025 U+00E9.
- In exception messages quoted from the probes, every unit outside
  U+0020..U+007E and `\` is written `\uXXXX`, but `"` is kept as is (the
  messages contain quotes of their own).
- "Message" always means the exact `getMessage()` text. "IAE" is
  `java.lang.IllegalArgumentException`, "NPE" is
  `java.lang.NullPointerException`.
- "Unit" means a UTF-16 code unit. Java strings are sequences of units and may
  hold unpaired surrogates; both methods work on units, and this matters at
  several points below.
- `U+FFFD` is the replacement character, written `\uFFFD` in results.

## 1. `URLEncoder.encode(s, UTF_8)`

### 1.1 Rules

The input is taken code point by code point (a high surrogate immediately
followed by a low surrogate is one supplementary code point):

1. The 66 units `a`..`z`, `A`..`Z`, `0`..`9`, `.`, `-`, `*`, `_` are copied
   unchanged. Exhaustive check over U+0000..U+007F: exactly these, no others
   (`urlencode.out.txt` §1).
2. Space U+0020 becomes `+`.
3. Every other code point becomes its UTF-8 bytes (1 to 4, RFC 3629), each
   written as `%` followed by two **upper-case** hex digits (`0`-`9`, `A`-`F`).
   This includes all other ASCII characters: `+` → `%2B`, `%` → `%25`,
   `~` → `%7E`, `!'()` → `%21%27%28%29`, NUL → `%00`, DEL → `%7F`.
4. An **unpaired surrogate** (a high surrogate not followed by a low
   surrogate, or a low surrogate not preceded by a high surrogate) is replaced
   by `?` U+003F before encoding, so it becomes `%3F`, one `%3F` per unpaired
   unit. Note that `?` itself also encodes to `%3F`, so the two are
   indistinguishable in the output.
5. Each code point's output depends only on that code point: the same code
   point gives the same text alone or between other characters.

The output is always pure ASCII, drawn from the 66 safe units, `+`, `%`, and
`A`-`F`. `encode("", UTF_8)` is `""`.

Checks: all 1,112,064 Unicode scalar values (every code point except
U+D800..U+DFFF), each encoded alone, agree with rules 1-3 written as an
independent reference model (§3 of the probe: 0 differences); 74,299 of them,
each between `a` and `b`, also agree (§4); all 2,048 surrogate units, alone and
between `a` and `b`, give `%3F` (§7).

### 1.2 Observed values

| Input | Result |
|---|---|
| `""` | `""` |
| `"The string \u00FC@foo-bar"` | `"The+string+%C3%BC%40foo-bar"` (the Javadoc example) |
| `"a b"` / `"  "` | `"a+b"` / `"++"` |
| `"+"` / `"%"` / `"%41"` | `"%2B"` / `"%25"` / `"%2541"` |
| `"\u0080"` | `"%C2%80"` |
| `"\u00E9"` | `"%C3%A9"` |
| `"\u07FF"` / `"\u0800"` | `"%DF%BF"` / `"%E0%A0%80"` |
| `"\u20AC"` | `"%E2%82%AC"` |
| `"\uFEFF"` / `"\uFFFD"` / `"\uFFFF"` | `"%EF%BB%BF"` / `"%EF%BF%BD"` / `"%EF%BF%BF"` |
| `"\uD800\uDC00"` (U+10000) | `"%F0%90%80%80"` |
| `"\uD83D\uDE00"` (U+1F600) | `"%F0%9F%98%80"` |
| `"\uDBFF\uDFFF"` (U+10FFFF) | `"%F4%8F%BF%BF"` |
| `"caf\u00E9 \u20AC\uD83D\uDE00.txt"` | `"caf%C3%A9+%E2%82%AC%F0%9F%98%80.txt"` |
| `"http://example.com/a?b=c&d=e#f"` | `"http%3A%2F%2Fexample.com%2Fa%3Fb%3Dc%26d%3De%23f"` |
| `"\u0130stanbul"` | `"%C4%B0stanbul"` |

### 1.3 Unpaired surrogates

| Input | Result |
|---|---|
| `"\uD800"` / `"\uDBFF"` (high alone) | `"%3F"` |
| `"\uDC00"` / `"\uDFFF"` (low alone) | `"%3F"` |
| `"a\uD800"` (high at end) | `"a%3F"` |
| `"a\uD800b"` / `"a\uDC00b"` | `"a%3Fb"` |
| `"\uDC00\uD800"` (reversed pair) | `"%3F%3F"` |
| `"\uD800\uD800"` (two highs) | `"%3F%3F"` |
| `"\uDC00\uDC00"` (two lows) | `"%3F%3F"` |
| `"\uD800\uD800\uD800"` | `"%3F%3F%3F"` |
| `"\uD800\uD800\uDC00"` | `"%3F%F0%90%80%80"` (the second high pairs with the low) |
| `"\uD800\uDC00\uDC00"` | `"%F0%90%80%80%3F"` |
| `"\uDC00\uD800\uDC00"` | `"%3F%F0%90%80%80"` |
| `"\uD83D\uDE00\uD800"` | `"%F0%9F%98%80%3F"` |
| `"\uD800 \uDC00"` | `"%3F+%3F"` (a pair split by space is two unpaired units) |
| `"\uD800+\uDC00"` / `"\uD800.\uDC00"` / `"\uD800%\uDC00"` | `"%3F%2B%3F"` / `"%3F.%3F"` / `"%3F%25%3F"` |
| `"\uD800\u00E9\uDC00"` | `"%3F%C3%A9%3F"` |

### 1.4 Arguments and the `String` overload

| Call | Result |
|---|---|
| `encode(null, UTF_8)` | NPE: `Cannot invoke "String.length()" because "s" is null` |
| `encode("a", (Charset) null)` | NPE: `charset` |
| `encode("", (Charset) null)` | NPE: `charset` (checked even for empty input) |
| `encode(null, (Charset) null)` | NPE: `charset` (the charset is checked first) |
| `encode(null, "UTF-8")` | NPE: `Cannot invoke "String.length()" because "s" is null` |
| `encode("a", (String) null)` | NPE: `charsetName` |
| `encode("a", "bogus")` | `java.io.UnsupportedEncodingException: bogus` |
| `encode("\u00E9", "utf8")`, `encode("\u00E9", "utf-8")` | `"%C3%A9"` (names are case-insensitive, aliases accepted) |

`encode(s, "UTF-8")` gave the same result as `encode(s, UTF_8)` on all 177
cases of the probe.

The `Cannot invoke ...` texts are the JVM's "helpful NullPointerException"
messages, which are on by default. With
`-XX:-ShowCodeDetailsInExceptionMessages` the same NPEs have a `null` message,
while `charset` stays (`urlnpe.out.txt`). Elasticsearch 9.6.0 does not set that
flag. Neither does the default charset matter: running with
`-Dfile.encoding=ISO-8859-1` changes nothing.

## 2. `URLDecoder.decode(s, UTF_8)`

### 2.1 Rules

The input is scanned unit by unit, left to right:

1. `+` becomes a space U+0020.
2. `%` starts an **escape**: the `%` and the next two units. Several escapes
   in direct succession (`%xx%yy%zz…`, nothing between them) form one **run**.
   For each escape in turn:
   - If fewer than two units follow the `%` in the whole string, decoding
     fails with IAE `URLDecoder: Incomplete trailing escape (%) pattern`.
     This check comes first: `"%g"` and `"%+"` report this message, not an
     illegal hex digit.
   - Otherwise both units must be ASCII hex digits, `0`-`9`, `A`-`F` or
     `a`-`f`, in any mix of case. The first of the two that is not one makes
     decoding fail with IAE
     `URLDecoder: Illegal hex characters in escape (%) pattern - not a hexadecimal digit: "<c>" = <n>`
     (see §2.4).
   - The escape stands for the byte with that hex value, 0x00..0xFF.
3. The bytes of one run are decoded together as UTF-8, with malformed input
   replaced by U+FFFD as described in §2.3, and the resulting units are
   appended.
4. Every other unit is copied unchanged: ASCII (including space, `~`, `&`,
   `=`, `*`), non-ASCII characters, U+FFFD, and also unpaired surrogates.
   Exhaustive check: every unit U+0000..U+FFFF other than `%` and `+`, alone
   and between `a` and `b`, comes out unchanged (§19).

Decoding is all or nothing: on any exception there is no partial result. The
first error from the left wins. Everything before it, valid or not, does not
matter: `"%C3%A9%zz"`, `"%zz%"` and `"%zz%4"` all report the illegal `z`, and
`"%41%"` reports the incomplete escape.

`"%2B"` decodes to `+`, not a space, and `"%25"` to `%`, which is not
decoded again: `"%2541"` → `"%41"`. `decode("", UTF_8)` is `""`.

Units, not code points, are counted: `"%\u00E9"` (one unit after the `%`) is
an incomplete escape, but `"%\uD83D\uDE00"` (one supplementary character, two
units) is a complete escape whose first unit, the high surrogate, is an
illegal hex digit.

### 2.2 Hex digits inside an escape

Only the 22 ASCII hex digits are accepted, in either position, with their
usual values (`0`-`9` → 0-9, `A`-`F` and `a`-`f` → 10-15). The probe tried
every unit U+0000..U+FFFF as the first unit (`"%" + c + "0"`) and as the
second unit (`"%0" + c`): exactly these 22 were accepted in each position, and
every one of the other 65,514 failed with the message naming that unit (§13).
Every pair of printable ASCII units after `%` other than two hex digits fails
too (§14).

In particular, none of these are accepted, and each fails with the
illegal-hex message naming the unit:

- full-width digits and letters: `"%\uFF10\uFF11"`, `"%\uFF21\uFF21"`,
  `"%\uFF41\uFF41"`, `"%4\uFF11"`;
- other Unicode decimal digits: Arabic-Indic `"%\u0664\u0661"`, extended
  Arabic-Indic `"%\u06F4\u06F1"`, Devanagari `"%\u0966\u0967"`, Thai
  `"%\u0E54\u0E51"`, mathematical bold digits `"%\uD835\uDFCE\uD835\uDFCF"`
  (the high surrogate U+D835 is named);
- superscripts, circled digits, fractions, Greek and Cyrillic letters:
  `"%\u00B2\u00B3"`, `"%\u2460\u2461"`, `"%\u2154\u2155"`,
  `"%\u0391\u0392"`, `"%\u0430\u0431"`;
- signs: `"%+1"`, `"%-1"`, `"%-0"`, `"%+F"` all fail naming `+` or `-`. No
  escape ever produces a negative value, and there is no "negative value"
  message.

### 2.3 UTF-8 decoding of a run, and U+FFFD counts

Each run is decoded on its own. Well-formed UTF-8 (RFC 3629, Unicode Table
3-7) decodes to its code points; supplementary code points become a surrogate
pair. Noncharacters and the BOM are ordinary: `"%EF%BF%BF"` → `"\uFFFF"`,
`"%EF%BF%BE"` → `"\uFFFE"`, `"%EF%B7%90"` → `"\uFDD0"`, `"%EF%BB%BFabc"` →
`"\uFEFFabc"` (a leading BOM is kept).

Malformed bytes are replaced as follows. Within the run, at each position:

| Byte at the position | What it needs next | Result |
|---|---|---|
| 00..7F | nothing | that ASCII character |
| 80..BF (continuation with no lead), C0, C1, F5..FF | — | one U+FFFD; move on by 1 byte |
| C2..DF | 1 byte 80..BF | one code point, U+0080..U+07FF |
| E0 | A0..BF, then 80..BF | one code point, U+0800..U+0FFF |
| E1..EC, EE, EF | 80..BF, then 80..BF | one code point |
| **ED** | **80..BF**, then 80..BF | one code point if the second byte is 80..9F; **one U+FFFD for all 3 bytes** if the second byte is A0..BF (a UTF-16 surrogate encoded in UTF-8) |
| F0 | 90..BF, then 80..BF, 80..BF | one supplementary code point |
| F1..F3 | 80..BF, then 80..BF, 80..BF | one supplementary code point |
| F4 | 80..8F, then 80..BF, 80..BF | one supplementary code point, up to U+10FFFF |

When a lead byte (C2..F4) is followed by a byte outside the range it needs at
that point, or the run ends first, the lead byte together with the
continuation bytes accepted so far becomes **one** U+FFFD. Decoding then
resumes at the byte that did not fit (it is examined afresh, so it can start a
new sequence); if the run ended, the U+FFFD is the last thing the run
produces.

This is the Unicode "U+FFFD substitution of maximal subparts" practice with
**one exception, for the lead byte ED**: Unicode's table allows only 80..9F
after ED, so it would give `ED A0` as two U+FFFD and `ED A0 80` as three. The
pinned JDK accepts A0..BF after ED structurally, then replaces a complete
surrogate sequence `ED A0..BF 80..BF` with a single U+FFFD, and an incomplete
`ED A0..BF` (followed by a non-continuation byte or by the end of the run)
with a single U+FFFD as well.

Checks (`urldecode.out.txt` §15-§16c), each against a reference model of
the rule above (the "observed model" in the probe), 0 differences:

- all 16,843,008 runs of 1, 2 or 3 escaped bytes (every byte value);
- 6,008,102 runs of 4, 5 or 6 bytes drawn from the boundary values
  00 41 7F 80 8F 90 9F A0 BF C0 C1 C2 DF E0 E1 EC ED EE EF F0 F1 F3 F4 F5 F7
  F8 FB FC FE FF;
- 2,000,000 random runs of 1 to 12 bytes;
- 500,000 random pairs of runs separated by one plain unit or `+`.

The pure Unicode model differs on 16,416 of the 1-3-byte runs and on 304,378
of the 4-6-byte runs, every one of them a run containing ED followed by
A0..BF. Lower-case hex gives the same result as upper-case on every 1- and
2-byte run (§17), and `decode(encode(x))` = `x` for every Unicode scalar value
(§18).

Observed values:

| Input | Result | U+FFFD count and why |
|---|---|---|
| `"%80"`, `"%BF"` | `"\uFFFD"` | 1: lone continuation |
| `"%80%80%80"` | `"\uFFFD\uFFFD\uFFFD"` | 3: one per lone continuation |
| `"%C0"`, `"%C1"`, `"%F5"`, `"%F8"`, `"%FC"`, `"%FE"`, `"%FF"` | `"\uFFFD"` | 1: never a valid lead |
| `"%FF%FE"` | `"\uFFFD\uFFFD"` | 2 |
| `"%80%41"`, `"%FF%41"` | `"\uFFFDA"` | 1 |
| `"%C3"` | `"\uFFFD"` | 1: truncated at end of run |
| `"%C3%41"` / `"%C3a"` | `"\uFFFDA"` / `"\uFFFDa"` | 1 |
| `"%C3%C3%A9"` | `"\uFFFD\u00E9"` | 1, then the second C3 starts a valid pair |
| `"%E2"`, `"%E2%82"` | `"\uFFFD"` | 1 |
| `"%E2%82%41"` | `"\uFFFDA"` | 1 for `E2 82` |
| `"%E2%41%AC"` | `"\uFFFDA\uFFFD"` | 1 for `E2`, 1 for lone `AC` |
| `"%E2%82%E2%82%AC"` | `"\uFFFD\u20AC"` | 1 |
| `"%F0"`, `"%F0%9F"`, `"%F0%9F%98"` | `"\uFFFD"` | 1 |
| `"%F0%9F%98%41"` | `"\uFFFDA"` | 1 |
| `"%F0%9F%41%80"` | `"\uFFFDA\uFFFD"` | 1 + 1 |
| `"%F0%41%98%80"` | `"\uFFFDA\uFFFD\uFFFD"` | 1 + 2 lone continuations |
| `"%F0%9F%98%F0%9F%98%80"` | `"\uFFFD\uD83D\uDE00"` | 1 |
| `"%F1%80%80"`, `"%F4%8F%BF"` | `"\uFFFD"` | 1: truncated |
| `"%C0%80"`, `"%C0%AF"`, `"%C1%BF"` | `"\uFFFD\uFFFD"` | 2: overlong; C0/C1 and the continuation each |
| `"%E0%80%80"`, `"%E0%80%AF"`, `"%E0%9F%BF"` | `"\uFFFD\uFFFD\uFFFD"` | 3: overlong; E0 then two lone continuations |
| `"%E0%A0%80"` | `"\u0800"` | 0 |
| `"%F0%80%80%80"`, `"%F0%8F%BF%BF"` | `"\uFFFD\uFFFD\uFFFD\uFFFD"` | 4: overlong |
| `"%F0%90%80%80"` | `"\uD800\uDC00"` | 0 |
| `"%F8%88%80%80%80"` | 5 × U+FFFD | 5: old 5-byte form |
| `"%FC%84%80%80%80%80"` | 6 × U+FFFD | 6: old 6-byte form |
| `"%ED%A0%80"`, `"%ED%AF%BF"`, `"%ED%B0%80"`, `"%ED%BF%BF"` | `"\uFFFD"` | **1** for the 3-byte surrogate |
| `"%ED%A0%BD%ED%B8%80"` (CESU-8 of U+1F600) | `"\uFFFD\uFFFD"` | 2: one per surrogate half |
| `"%ED%A0"` | `"\uFFFD"` | **1** (Unicode practice would give 2) |
| `"%ED%80"` | `"\uFFFD"` | 1: truncated |
| `"%ED%9F%BF"` | `"\uD7FF"` | 0 |
| `"%EDa"` | `"\uFFFDa"` | 1 |
| `"%F4%90%80%80"`, `"%F4%BF%BF%BF"` | 4 × U+FFFD | 4: above U+10FFFF; F4 then three lone continuations |
| `"%F4%90"` / `"%F4%90%80"` | 2 / 3 × U+FFFD | |
| `"%F5%80%80%80"`, `"%F7%BF%BF%BF"` | 4 × U+FFFD | 4 |
| `"%F4%8F%BF%BF"` | `"\uDBFF\uDFFF"` | 0: U+10FFFF |

### 2.4 Runs are broken by `+` and by any plain unit

A run ends at the first unit that is not `%`. A `+`, a space, or any other
plain unit between two escapes splits them into two runs, which are decoded
independently. A UTF-8 sequence split that way is malformed on both sides:

| Input | Result |
|---|---|
| `"%C3+%A9"` | `"\uFFFD \uFFFD"` |
| `"%C3a%A9"` | `"\uFFFDa\uFFFD"` |
| `"%C3.%A9"` | `"\uFFFD.\uFFFD"` |
| `"%C3\u00E9%A9"` | `"\uFFFD\u00E9\uFFFD"` |
| `"%E2%82+%AC"` | `"\uFFFD \uFFFD"` |
| `"%E2+%82%AC"` | `"\uFFFD \uFFFD\uFFFD"` |
| `"%F0%9F%98a%80"` | `"\uFFFDa\uFFFD"` |

An escape that decodes to `+` or `%` does not split the run, because it is
itself part of the run; it is just one more byte, and an ASCII byte ends any
pending sequence in the run: `"%C3%2B%A9"` → `"\uFFFD+\uFFFD"`,
`"%C3%25%A9"` → `"\uFFFD%\uFFFD"`.

Well-formed runs: `"%C3%A9"`, `"%c3%a9"`, `"%C3%a9"`, `"%c3%A9"` → `"\u00E9"`;
`"%E2%82%AC"` → `"\u20AC"`; `"%F0%9F%98%80"` and `"%f0%9f%98%80"` →
`"\uD83D\uDE00"`; `"%41+%42"` → `"A B"`; `"a%41b"` → `"aAb"`;
`"\u00E9%C3%A9"` → `"\u00E9\u00E9"`;
`"caf%C3%A9+%E2%82%AC%F0%9F%98%80.txt"` →
`"caf\u00E9 \u20AC\uD83D\uDE00.txt"`.

### 2.5 Exception messages

Both are IAE with these exact messages, and no others occur for a non-null
string:

```
URLDecoder: Incomplete trailing escape (%) pattern
URLDecoder: Illegal hex characters in escape (%) pattern - not a hexadecimal digit: "<c>" = <n>
```

In the second, `<c>` is the offending unit itself, inserted raw and unescaped
(it can be `"`, `\`, NUL, U+FFFD or an unpaired surrogate), and `<n>` is its
value as a decimal number, 0..65535. When both units after `%` are bad, the
first one is named (checked on 9,717 failing pairs, §14b). Examples:

| Input | Message after `URLDecoder: Illegal hex characters in escape (%) pattern - not a hexadecimal digit: ` |
|---|---|
| `"%4g"`, `"%g4"`, `"%gg"`, `"%gz"` | `"g" = 103` |
| `"%zg"`, `"%zz"`, `"a%zzb"` | `"z" = 122` |
| `"%G0"`, `"%0G"` | `"G" = 71` |
| `"%%%"`, `"%%41"`, `"%4%41"` | `"%" = 37` |
| `"% 1"`, `"%1 "` | `" " = 32` |
| `"%+1"`, `"%+0"`, `"%++"` | `"+" = 43` |
| `"%-1"`, `"%-0"`, `"%--"` | `"-" = 45` |
| `"%x1"`, `"%0x"` | `"x" = 120` |
| `"%\u00224"` | `""" = 34` (three quote marks in a row) |
| `"%\u005C4"` | `"\" = 92` (written `"\u005C" = 92` in the probe output) |
| `"%\u0000\u0000"`, `"%0\u0000"` | the NUL unit between the quotes, `= 0` |
| `"%\u00E91"`, `"%1\u00E9"` | `"é" = 233` |
| `"%\uFFFD0"` | U+FFFD between the quotes, `= 65533` |
| `"%\uD83D\uDE00"` | the lone high surrogate U+D83D between the quotes, `= 55357` |
| `"%a\uDC00"`, `"%4\uD800"` | the lone surrogate, `= 56320` / `= 55296` |
| `"%\uFF10\uFF11"` | U+FF10 between the quotes, `= 65296` |
| `"%\u0664\u0661"` | U+0664 between the quotes, `= 1636` |

| Input | Incomplete trailing escape? |
|---|---|
| `"%"`, `"a%"`, `"abc%"`, `"+%"`, `"%%"` | yes |
| `"%4"`, `"a%4"`, `"%g"`, `"%+"`, `"%-"`, `"%\u00E9"` | yes |
| `"%41%"`, `"%41%4"`, `"%C3%"`, `"%C3%A"`, `"%C3%A9%"` | yes |
| `"%\uD83D\uDE00"` | no: two units follow, illegal hex |

### 2.6 Arguments and the `String` overload

| Call | Result |
|---|---|
| `decode(null, UTF_8)` | NPE: `Cannot invoke "String.length()" because "s" is null` |
| `decode("a", (Charset) null)`, `decode("", (Charset) null)` | NPE: `Charset` (capital C, unlike the encoder's `charset`) |
| `decode(null, (Charset) null)` | NPE: `Charset` (the charset is checked first) |
| `decode(null, "UTF-8")` | NPE: `Cannot invoke "String.length()" because "s" is null` |
| `decode("a", (String) null)` | NPE: `Cannot invoke "String.isEmpty()" because "enc" is null` |
| `decode("", "")`, `decode("a", "")` | `java.io.UnsupportedEncodingException: URLDecoder: empty string enc parameter` |
| `decode("a", "bogus")`, `decode("a+b", "bogus")`, `decode("%41", "bogus")`, `decode("%", "bogus")`, `decode("%zz", "bogus")` | `java.io.UnsupportedEncodingException: bogus` |
| `decode("%C3%A9", "utf8")`, `decode("%C3%A9", "utf-8")` | `"\u00E9"` |
| `decode("%C3", "utf8")` | `"\uFFFD"` |

`decode(s, "UTF-8")` gave the same result or exception as `decode(s, UTF_8)`
on all 223 cases of the probe. With a named charset the name is looked up
first, before the string is examined: an unknown name fails even when the
string has no escapes, and before any escape error. The Javadoc's "If
character encoding needs to be consulted, but named character encoding is not
supported" suggests otherwise; the observed behaviour is as stated.

The `Cannot invoke ...` NPE messages depend on helpful NPE messages, as in
§1.4: with `-XX:-ShowCodeDetailsInExceptionMessages` they are `null`, while
`Charset` stays. The default charset has no effect on `decode(s, UTF_8)`
(`urlnpe.out.txt`).

## 3. Javadoc versus observation

- `URLDecoder` class description: illegal strings may be "left alone" or
  rejected with IAE, "left to the implementation". Observed: malformed escape
  syntax is always rejected (§2.5); plain units outside the documented safe
  set (space, `~`, non-ASCII, unpaired surrogates) are always left alone
  (§2.1 rule 4); malformed UTF-8 byte runs are replaced, never rejected
  (§2.3), as `decode(String, Charset)` documents ("Erroneous bytes are replaced
  with the supplied Charset's replacement value").
- The Javadoc does not say how many U+FFFD a malformed run gives; §2.3 gives
  the observed rule.
- `URLEncoder`: the Javadoc does not fix the hex case; observed: upper case.
  "Malformed" input is replaced by "the Charset's replacement values";
  observed: each unpaired surrogate becomes `?`, so `%3F`.

## 4. Open points

- The exception message of `decode` can contain any UTF-16 unit, including an
  unpaired surrogate (§2.5), and `decode` passes unpaired surrogates in its
  input through unchanged (§2.1). How a value with an unpaired surrogate can
  reach these methods from an Elasticsearch request, and how such a message or
  value is then serialised in a response, is outside this spec.
- Only Windows x86_64 was observed. Nothing seen depends on the operating
  system, the default charset or the locale.
