# `java.util.Properties.load`: input format and results

Pinned JDK, method and notation: see `README.md`. In this document a byte or
char sequence is written in the probe notation: `"k=a\\\x0Ab"` is the bytes
`k`, `=`, `a`, backslash, LF, `b`. Results are written `{N} "key"="value" ...`.
Each table row is a probe case; the probe file is named in each section.

"Javadoc" means the Java SE 27 API documentation of `java.util.Properties`.
Each rule says whether the Javadoc states it (**Javadoc**), the observed
behaviour adds to it (**Observed, beyond Javadoc**), or they differ
(**Observed, differs**).

## 1. The operation

Elasticsearch does, for a descriptor file:

1. `Properties props = new Properties();`
2. `props.load(stream)` with `stream` a byte stream over the file.
3. For each name in `props.stringPropertyNames()`, the pair
   (name, `props.getProperty(name)`), collected into a map.

So the input is a sequence of bytes and the output is a set of
(key, value) pairs of Java strings (UTF-16), with unique keys. This document
specifies that mapping, and the exceptions it can throw.

`load(Reader)` applies the same format to chars. Every probe case was also run
through `load(Reader)` on the ISO 8859-1 decoding of the bytes, and through a
stream that delivers one byte per `read` call; all results were identical
(`-- ... differing ...: 0` at the end of every probe output). The result does
not depend on how the stream splits its reads.

## 2. Decoding bytes to chars (`decode.jsh`)

**Javadoc** (`load(InputStream)`): the stream "is assumed to use the ISO 8859-1
character encoding; that is each byte is one Latin1 character."

**Observed:**

- Every byte 0x00..0xFF becomes the char with the same value, U+0000..U+00FF.
  Checked for all of 0x80..0xFF as a one-byte value, and for 0x00..0x08,
  0x0B, 0x0E..0x1F and 0x7F inside a value.
- There is no UTF-8 decoding and no error for invalid UTF-8:

  | Input | Result |
  |---|---|
  | `"k=\xE9"` | `{1} "k"="\u00E9"` |
  | `"k=\xC3\xA9"` (UTF-8 `é`) | `{1} "k"="\u00C3\u00A9"` |
  | `"k=\xE2\x82\xAC"` (UTF-8 `€`) | `{1} "k"="\u00E2\u0082\u00AC"` |
  | `"k=\xF0\x9F\x98\x80"` (UTF-8 U+1F600) | `{1} "k"="\u00F0\u009F\u0098\u0080"` |
  | `"\xC3\xA9=v"` | `{1} "\u00C3\u00A9"="v"` |
  | `"k=\x00x"` | `{1} "k"="\u0000x"` |
  | `"\x00=v"` | `{1} "\u0000"="v"` |

- **Observed, beyond Javadoc:** a byte order mark is not recognised. Its bytes
  are ordinary Latin-1 chars and become part of the first key, or of a key
  that would otherwise have been a comment:

  | Input | Result |
  |---|---|
  | `"\xEF\xBB\xBFk=v"` | `{1} "\u00EF\u00BB\u00BFk"="v"` |
  | `"\xEF\xBB\xBF#c\x0Ak=v"` | `{2} "k"="v" "\u00EF\u00BB\u00BF#c"=""` |
  | `"\xEF\xBB\xBF\x0Ak=v"` | `{2} "k"="v" "\u00EF\u00BB\u00BF"=""` |
  | `"\xEF\xBB\xBF k=v"` | `{1} "\u00EF\u00BB\u00BF"="k=v"` |
  | `"\xFE\xFF\x00k\x00=\x00v"` (UTF-16BE) | `{1} "\u00FE\u00FF\u0000k\u0000"="\u0000v"` |
  | `"\xFF\xFEk\x00=\x00v\x00"` (UTF-16LE) | `{1} "\u00FF\u00FEk\u0000"="\u0000v\u0000"` |

  Through `load(Reader)`, a U+FEFF char is not white space either:
  `"\uFEFFk=v"` gives `{1} "\uFEFFk"="v"`, and `"\uFEFF#c\nk=v"` gives
  `{2} "k"="v" "\uFEFF#c"=""`.
- `load(Reader)` passes chars above U+00FF through unchanged
  (`"k=\u20AC\u0100"` gives `"k"="\u20AC\u0100"`). Through
  `load(InputStream)` such chars can only arise from `\u` escapes (§6).

Everything below is stated in terms of the decoded chars.

## 3. Character classes (`decode.jsh`, `lines.jsh`)

- **Line terminators** (**Javadoc**): LF (U+000A), CR (U+000D), and the pair
  CR LF, which is one terminator. **Observed:** LF CR is two terminators (an
  empty line between them); CR CR LF is CR then CR LF.

  | Input | Result |
  |---|---|
  | `"a=1\x0Ab=2"`, `"a=1\x0Db=2"`, `"a=1\x0D\x0Ab=2"` | `{2} "a"="1" "b"="2"` |
  | `"a=1\x0A\x0Db=2"`, `"a=1\x0D\x0D\x0Ab=2"` | `{2} "a"="1" "b"="2"` |
  | `"a=1"`, `"a=1\x0A"`, `"a=1\x0D"`, `"a=1\x0D\x0A"` | `{1} "a"="1"` |

  No other char ends a line: U+0085 (byte 0x85), VT, FF and NUL do not.
- **White space** (**Javadoc**): space (U+0020), tab (U+0009), form feed
  (U+000C), and nothing else. **Observed**, confirming: VT (U+000B), NUL,
  U+001C..U+001F, U+0085, U+00A0 and U+FEFF are ordinary characters. They do
  not count as leading white space, do not end a key, are not skipped before
  a value, and do not make a line blank:

  | Input | Result |
  |---|---|
  | `"\x0Bk=v"` | `{1} "\u000Bk"="v"` |
  | `"k\x0Bv"` | `{1} "k\u000Bv"=""` |
  | `"k=\x0Bv"` | `{1} "k"="\u000Bv"` |
  | `"\xA0k=v"` | `{1} "\u00A0k"="v"` |
  | `"k\x1Cv"` | `{1} "k\u001Cv"=""` |
  | `"\x0B\x0Ak=v"` | `{2} "\u000B"="" "k"="v"` |
  | `"k\x0Cv"` | `{1} "k"="v"` |
  | `"\x0Ck=v"`, `"\x09k=v"`, `" k=v"` | `{1} "k"="v"` |

## 4. Natural lines, logical lines, blank lines and comments (`lines.jsh`, `edge.jsh`)

### 4.1 Natural and logical lines

**Javadoc:** a *natural line* is the chars up to a line terminator or the end
of the stream. A *logical line* holds one key-element pair and may span
several adjacent natural lines joined by continuation (§4.4).

Processing is: split into logical lines (§4.2 – §4.5), split each into a raw
key and raw value (§5), then apply escape processing to each (§6), then store
the pair (§7). Escape processing comes last, so a char produced by an escape
never acts as a terminator, separator, white space, comment marker or
continuation backslash.

### 4.2 Leading white space and blank lines

- **Javadoc:** leading white space of a line is not part of the key.
- **Javadoc:** a natural line holding only white space is blank and ignored.
  **Observed:** so is an empty line. Input that is empty or only white space
  and terminators gives `{0}`:

  | Input | Result |
  |---|---|
  | `""`, `"\x0A"`, `"\x0D\x0A\x0D\x0A"`, `"   "` | `{0}` |
  | `" \x09\x0C\x0A \x09\x0C"` | `{0}` |
  | `"\x0C\x0Aa=1"`, `"\x09\x0Aa=1"` | `{1} "a"="1"` |

### 4.3 Comment lines

**Javadoc:** "A comment line has an ASCII `'#'` or `'!'` as its first
non-whitespace character"; it is ignored. A comment line "cannot be extended"
by a trailing backslash: "every natural line that is a comment must have its
own comment indicator".

**Observed:**

- White space (space, tab, form feed) before the marker is allowed.
- The marker counts only as the first non-white-space char of a logical
  line. Anywhere else, `#` and `!` are ordinary data: in a value, at the start
  of a value, after a separator, or escaped at the start of a key.
- The comment ends at the end of its natural line, whatever it ends with. A
  trailing backslash, odd or even, does not continue it.
- The text of a comment is not escape-processed: a malformed `\u` in a
  comment does not throw.
- If a logical line starts with nothing but white space and continuations,
  the comment check applies to the first non-white-space char after them
  (it is still the start of the logical line). So `"  \\\x0A#c"` is a
  comment. But once a key has started, a continuation line beginning with `#`
  or `!` is data (§4.4).

| Input | Result |
|---|---|
| `"#c\x0Ak=v"`, `"!c\x0Ak=v"`, `"  #c\x0Ak=v"`, `"\x09!c\x0Ak=v"`, `"\x0C#c\x0Ak=v"` | `{1} "k"="v"` |
| `"#k=v"`, `"!"`, `"#=v"` | `{0}` |
| `"# k=v\x0D\x0A!k2=v2\x0Dk3=v3"` | `{1} "k3"="v3"` |
| `"k=v#c"` | `{1} "k"="v#c"` |
| `"k=v !c"` | `{1} "k"="v !c"` |
| `"k #c"` | `{1} "k"="#c"` |
| `"k\x09!c"` | `{1} "k"="!c"` |
| `"k=#v"` | `{1} "k"="#v"` |
| `"\\#k=v"` | `{1} "#k"="v"` |
| `"\\!k=v"` | `{1} "!k"="v"` |
| `"\\u0023k=v"` | `{1} "#k"="v"` |
| `"#c\\\x0Ak=v"`, `"#c\\\x0A  k=v"`, `"!c\\\x0D\x0Ak=v"` | `{1} "k"="v"` |
| `"#c\\"` | `{0}` |
| `"#a\\\x0A#b\\\x0Ak=v"` | `{1} "k"="v"` |
| `"#\\uZZZZ\x0Ak=v"`, `"!\\u12\x0Ak=v"` | `{1} "k"="v"` |
| `"#\\u"` | `{0}` |
| `"  \\\x0A#c"`, `"\\\x0A#c"` | `{0}` |
| `"\\\x0A  !c\x0Ak=v"` | `{1} "k"="v"` |
| `"a=1\x0D  #c\x0D  b=2"` | `{2} "a"="1" "b"="2"` |

### 4.4 Line continuation

**Javadoc:** a line terminator is escaped by a backslash, and "there must be
an odd number of contiguous backslashes for the line terminator to be
escaped"; "a non-zero even number of 2n contiguous backslashes before a line
terminator (or elsewhere) encodes n backslashes". When a logical line spans
natural lines, "the backslash escaping the line terminator sequence, the line
terminator sequence, and any white space at the start of the following line
have no effect on the key or element values". The removed parts "are not
replaced by one or more other characters".

**Observed**, confirming and adding:

- The backslashes are counted in the raw text. A backslash produced by
  `\u005c` does not count.
- A CR LF after the backslash is removed as one terminator; a lone CR
  continues just like LF.
- Only space, tab and form feed are removed from the start of the
  continuation line. White space before the backslash is kept.
- **Observed, beyond Javadoc:** if the continuation line is empty or only
  white space, the logical line ends there; the following natural line starts
  a new logical line.
- A continuation line that begins (after white space) with `#` or `!` is data
  if the logical line already has content.
- Continuation lines can themselves continue.
- Continuation can occur anywhere in the logical line: inside the key, between
  key and separator, after the separator, inside an escape sequence. Since the
  next line's leading white space is removed, `"k\\\x0A v"` continues the
  key (`"kv"`), not a separator.

| Input | Result |
|---|---|
| `"k=a\\\x0Ab"` | `{1} "k"="ab"` |
| `"k=a\\\\\x0Ab=c"` (2 backslashes) | `{2} "b"="c" "k"="a\\"` |
| `"k=a\\\\\\\x0Ab"` (3) | `{1} "k"="a\\b"` |
| `"k=a\\\\\\\\\x0Ab=c"` (4) | `{2} "b"="c" "k"="a\\\\"` |
| `"k=a\\\x0D\x0Ab"`, `"k=a\\\x0Db"` | `{1} "k"="ab"` |
| `"k=a\\\x0A\x0Db=c"` | `{2} "b"="c" "k"="a"` |
| `"k=a\\\x0A   b"`, `"k=a\\\x0A \x09\x0Cb"` | `{1} "k"="ab"` |
| `"k=a \\\x0A b"` | `{1} "k"="a b"` |
| `"k=a\\\x0A\\ b"` | `{1} "k"="a b"` |
| `"k=a\\\x0A\x0Bb"` | `{1} "k"="a\u000Bb"` |
| Javadoc `fruits` example (3 lines) | `{1} "fruits"="apple, banana, pear, cantaloupe, watermelon, kiwi, mango"` |
| `"k=a\\\x0A\x0Ab=c"`, `"k=a\\\x0A   \x0Ab=c"`, `"k=a\\\x0D\x0A\x0D\x0Ab=c"` | `{2} "b"="c" "k"="a"` |
| `"k=a\\\x0A   \\\x0A  b"`, `"k=a\\\x0A\\\x0Ab"` | `{1} "k"="ab"` |
| `"k=a\\\x0A#c"` | `{1} "k"="a#c"` |
| `"k=a\\\x0A  !c"` | `{1} "k"="a!c"` |
| `"k=\\\x0A#c"` | `{1} "k"="#c"` |
| `"k=a\\\x0A#b\\\x0Ac"` | `{1} "k"="a#bc"` |
| `"k=a\\\x0A!b\x0Ac=d"` | `{2} "c"="d" "k"="a!b"` |
| `"k\\\x0A=v"`, `"k\\\x0A  =v"`, `"k=\\\x0A  v"`, `"k \\\x0A  v"`, `"k \\\x0A  =v"` | `{1} "k"="v"` |
| `"k\\\x0A  x=v"` | `{1} "kx"="v"` |
| `"k\\\x0A v"` | `{1} "kv"=""` |
| `"\\\x0Ak=v"`, `"  \\\x0A  k=v"`, `"\\\x0A\x0Ak=v"` | `{1} "k"="v"` |
| `"k=\\u005c\x0Ab=c"` | `{2} "b"="c" "k"="\\"` |
| `"k=\\u005C\\u000a\x0Ab=c"` | `{2} "b"="c" "k"="\\\u000A"` |
| `"k=\\u12\\\x0A34"` | `{1} "k"="\u1234"` |
| `"k=\\u00\\\x0D\x0A  41"` | `{1} "k"="A"` |
| `"k=\\\x0At"` | `{1} "k"="t"` (not a tab) |

### 4.5 Continuation at the end of the input

**Observed, beyond Javadoc:**

- A backslash that would continue the line, but is followed by the end of the
  input (directly, or after its terminator and optional white space), is
  simply dropped. The logical line ends there.

  | Input | Result |
  |---|---|
  | `"k=a\\"`, `"k=a\\\x0A"`, `"k=a\\\x0D\x0A"`, `"k=a\\\x0D"`, `"k=a\\\x0A   "` | `{1} "k"="a"` |
  | `"k=a\\\x0A\\"` | `{1} "k"="a"` |
  | `"k=a\\\\"` (2 backslashes: an escaped backslash) | `{1} "k"="a\\"` |
  | `"k=\\"`, `"k\\"`, `"k=\\\x0A "`, `"k \\\x0A"` | `{1} "k"=""` |
  | `"\\\\"` | `{1} "\\"=""` |
  | `"\\\\\\"` | `{1} "\\"=""` |

- **Quirk.** A logical line that contains nothing but white space and
  continuation backslashes is normally ignored like a blank line. But when it
  is the last logical line and the input ends **immediately after a
  continuation backslash, or immediately after the single CR or LF that
  follows one**, it produces an entry with key `""` and value `""`. If any
  further char was read after the backslash's first terminator char (the LF
  of a CR LF, white space, or an empty line), there is no entry.

  | Input | Result |
  |---|---|
  | `"\\"`, `" \\"`, `"\x09\\"` | `{1} ""=""` |
  | `"\\\x0A"`, `"\\\x0D"`, `" \\\x0A"` | `{1} ""=""` |
  | `"\\\x0A\\"`, `"\\\x0A\\\x0A"`, `"\\\x0A \\"`, `"\\\x0A \\\x0A"`, `"\\\x0A\\\x0D"` | `{1} ""=""` |
  | `"\\\x0D\x0A"`, `" \\\x0D\x0A"`, `"\\\x0A\\\x0D\x0A"` | `{0}` |
  | `"\\\x0A "`, `"\\\x0A\x09"`, `"\\\x0A\x0A"`, `"\\\x0A \x0A"`, `"\\\x0A \\\x0A "` | `{0}` |
  | `"a=1\x0A\\"`, `"a=1\x0A  \\"`, `"a=1\x0A\\\x0A"`, `"a=1\x0A\\\x0D"` | `{2} ""="" "a"="1"` |
  | `"a=1\x0A\\\x0D\x0A"`, `"a=1\x0A\\\x0A "`, `"a=1\x0A\\\x0A\x0A"`, `"a=1\x0A \\\x0A "` | `{1} "a"="1"` |
  | `"#c\x0A\\"`, `"#c\\\x0A\\"`, `"\\\x0A#c\x0A\\"` | `{1} ""=""` |

  The quirk is invisible when the logical line has a key: `"k=v\\\x0A"` and
  `"k=v\\\x0A "` both give `{1} "k"="v"`. A backslash followed by a non-
  terminator char is not a continuation: `"\\ "` gives `{1} " "=""` and
  `"\\\x09"` gives `{1} "\u0009"=""`.

## 5. Key, separator and value (`keys.jsh`)

**Javadoc:** "The key contains all of the characters in the line starting
with the first non-whitespace character and up to, but not including, the
first unescaped `'='`, `':'`, or white space character other than a line
terminator. All of these key termination characters may be included in the
key by escaping them with a preceding backslash character". "Any white space
after the key is skipped; if the first non-whitespace character after the key
is `'='` or `':'`, then it is ignored and any white space characters after it
are also skipped. All remaining characters on the line become part of the
associated element string; if there are no remaining characters, the element
is the empty string `""`."

Restated, for one logical line with continuations removed:

1. Skip leading white space.
2. The raw key runs to the first `=`, `:`, space, tab or form feed that is not
   escaped, or to the end of the line. "Escaped" means preceded by an odd
   number of contiguous backslashes in the raw text, so in `k\\=v` the `=`
   ends the key, which is `k\` after escape processing.
3. Skip white space. Then, if the next char is `=` or `:`, skip exactly that
   one char, and skip white space again. When the key ended at `=` or `:`,
   that char is the one skipped.
4. The raw value is everything that remains, up to the end of the logical
   line, including trailing white space.
5. Escape processing (§6) is applied to the raw key and the raw value
   separately.

**Observed**, confirming, and adding the points marked:

- Exactly one separator char is consumed; a second `=` or `:` is the first
  char of the value.
- Trailing white space of the value is kept (**beyond Javadoc**: stated only
  implicitly by "all remaining characters").
- An escaped space or tab at the start of a value is kept (it is not white
  space when the value start is found).
- A separator written as a `\u` escape (`\u003d`, `\u003A`, `\u0020`,
  `\u0009`) is part of the key (**beyond Javadoc**, follows from escape
  processing being last).

| Input | Result |
|---|---|
| `"Truth = Beauty"`, `"Truth:Beauty"`, `"Truth                    :Beauty"` | `{1} "Truth"="Beauty"` |
| `"cheeses"` | `{1} "cheeses"=""` |
| `"\\:\\==v"` | `{1} ":="="v"` |
| `"k=v"`, `"k:v"`, `"k v"`, `"k\x09v"`, `"k\x0Cv"`, `"k = v"`, `"k : v"`, `"k  =  v"`, `"k \x09\x0C= \x09\x0Cv"`, `"k\x09\x09:\x09\x09v"` | `{1} "k"="v"` |
| `"k==v"`, `"k:=v"`, `"k :=v"`, `"k= =v"` | `{1} "k"="=v"` |
| `"k=:v"`, `"k::v"`, `"k:\x09:v"` | `{1} "k"=":v"` |
| `"k =  = v"` | `{1} "k"="= v"` |
| `"k = : v"` | `{1} "k"=": v"` |
| `"k  v=w"` | `{1} "k"="v=w"` |
| `"k  v:w"` | `{1} "k"="v:w"` |
| `"k v = w"` | `{1} "k"="v = w"` |
| `"k=a=b:c d"` | `{1} "k"="a=b:c d"` |
| `"k\\=x=v"` | `{1} "k=x"="v"` |
| `"k\\:x:v"` | `{1} "k:x"="v"` |
| `"k\\ x v"` | `{1} "k x"="v"` |
| `"k\\\x09x v"` | `{1} "k\u0009x"="v"` |
| `"\\ k=v"` | `{1} " k"="v"` |
| `"\\=k=v"` | `{1} "=k"="v"` |
| `"\\:=v"` | `{1} ":"="v"` |
| `"k\\==v"` | `{1} "k="="v"` |
| `"k\\\\=v"` | `{1} "k\\"="v"` |
| `"k\\\\\\=x=v"` | `{1} "k\\=x"="v"` |
| `"a\\u003db=c"` | `{1} "a=b"="c"` |
| `"a\\u003Ab:c"` | `{1} "a:b"="c"` |
| `"a\\u0020b c"` | `{1} "a b"="c"` |
| `"a\\u0009b=c"` | `{1} "a\u0009b"="c"` |
| `"\\u0020k=v"` | `{1} " k"="v"` |
| `"k=   v"` | `{1} "k"="v"` |
| `"k=v   "` | `{1} "k"="v   "` |
| `"k=  v  w  "` | `{1} "k"="v  w  "` |
| `"k=v\x09"`, `"k=v\x0C"` | `"k"="v\u0009"`, `"k"="v\u000C"` |
| `"k=\\ v"`, `"k= \\ v"`, `"k=\\u0020v"` | `{1} "k"=" v"` |
| `"k=\\  v"` | `{1} "k"="  v"` |
| `"k=v\\ "` | `{1} "k"="v "` |
| `"k=\\t v"` | `{1} "k"="\u0009 v"` |
| `"k=\\u0009v"` | `{1} "k"="\u0009v"` |

### 5.1 Empty keys and keys without a value

**Javadoc:** a line with only a key has the element `""` ("cheeses").

**Observed, beyond Javadoc:** a line whose first non-white-space char is an
unescaped separator `=` or `:` has the empty key `""`. It is stored like any
other key.

| Input | Result |
|---|---|
| `"=v"`, `":v"`, `" =v"`, `"\x09:v"` | `{1} ""="v"` |
| `"="`, `":"`, `" = "` | `{1} ""=""` |
| `"k"`, `"k="`, `"k:"`, `"k "`, `"k = "`, `"k ="`, `"  k  "` | `{1} "k"=""` |
| `"k\x00v"` (NUL is not a separator) | `{1} "k\u0000v"=""` |

## 6. Escape processing (`keys.jsh`, `errors.jsh`)

**Javadoc:** escapes are "similar to those used for character and string
literals", with these differences: octal escapes are not recognised; `\b` is
not a backspace; "a backslash character, `\`, before a non-valid escape
character" is "silently dropped" (so `\b` is `b`); quotes need no escape, and
`\"`, `\'` give the quote; "Only a single 'u' character is allowed in a
Unicode escape sequence."

Escapes apply to the raw key and the raw value (§5), never to comments.
Scanning left to right, a backslash and the char after it are replaced:

| Escape | Result |
|---|---|
| `\t` | U+0009 |
| `\n` | U+000A |
| `\r` | U+000D |
| `\f` | U+000C |
| `\u` + 4 hex digits | the UTF-16 code unit with that value |
| `\` + any other char `c` | `c` |

**Observed**, confirming, and adding:

- Hex digits are `0-9`, `a-f`, `A-F`, mixed case allowed. Exactly 4 are
  read; a 5th hex digit is an ordinary char (`\u00410` gives `A0`).
- Any code unit can result: U+0000, CR, LF, unpaired high or low surrogates,
  reversed surrogate pairs, U+FFFE, U+FFFF. Nothing is validated.
- Only lower-case `t n r f u` are special: `\N \T \R \F \U` give `N T R F U`.
- Escapes are not recursive: `\u005cu0041` gives the 6 chars `\u0041`.
- "Any other char" includes digits, `b`, `a`, `e`, `v`, `x`, quotes, `\`,
  `#`, `!`, `=`, `:`, space, tab, VT, NUL and non-ASCII chars.
- A backslash at the very end of a key or value can only occur at the end of
  the input (elsewhere it would be a continuation) and is dropped (§4.5).

| Input | Result |
|---|---|
| `"k=\\t\\n\\r\\f"` | `{1} "k"="\u0009\u000A\u000D\u000C"` |
| `"k\\t=v"` | `{1} "k\u0009"="v"` |
| `"k\\n\\r=v"` | `{1} "k\u000A\u000D"="v"` |
| `"k=\\b"` | `{1} "k"="b"` |
| `"k=\\z\\\"\\'\\#\\!\\=\\:\\ "` | `{1} "k"="z\"'#!=: "` |
| `"k=\\0\\1\\7"` | `{1} "k"="017"` |
| `"k=\\x41"` | `{1} "k"="x41"` |
| `"k=\\a\\e\\v"` | `{1} "k"="aev"` |
| `"k=\\N\\T\\R\\F\\U0041"` | `{1} "k"="NTRFU0041"` |
| `"k=\\\\"` | `{1} "k"="\\"` |
| `"k=\\\\\\\\"` | `{1} "k"="\\\\"` |
| `"k=\\\\t"` | `{1} "k"="\\t"` |
| `"k=\\u0041\\u00e9\\u00E9\\uabcd\\uABCD\\uAbCd"` | `{1} "k"="A\u00E9\u00E9\uABCD\uABCD\uABCD"` |
| `"\\u0041=v"` | `{1} "A"="v"` |
| `"k\\u0041=1"` | `{1} "kA"="1"` |
| `"k=\\u0000"` | `{1} "k"="\u0000"` |
| `"k=\\u000a\\u000D"` | `{1} "k"="\u000A\u000D"` |
| `"k=\\ud83d\\ude00"` | `{1} "k"="\uD83D\uDE00"` |
| `"k=\\ud83d"` | `{1} "k"="\uD83D"` |
| `"k=\\ude00\\ud83d"` | `{1} "k"="\uDE00\uD83D"` |
| `"k=\\uffff\\ufffe\\ufeff"` | `{1} "k"="\uFFFF\uFFFE\uFEFF"` |
| `"k=\\u00410"` | `{1} "k"="A0"` |
| `"k=\\u005cu0041"` | `{1} "k"="\\u0041"` |
| `"k=\\u005c\\u005c"` | `{1} "k"="\\\\"` |
| `"k=\\\xE9"` | `{1} "k"="\u00E9"` |
| `"k=\\\x00"` | `{1} "k"="\u0000"` |
| `"k=\\\x0Bx"` | `{1} "k"="\u000Bx"` |

### 6.1 Malformed `\u` escapes (`errors.jsh`)

**Javadoc:** `load` throws `IllegalArgumentException` "if the input stream
contains a malformed Unicode escape sequence" (`load(Reader)`: "if a
malformed Unicode escape appears in the input").

**Observed:** a `\u` escape is malformed when the 4 chars after `u`, within
the same raw key or raw value (after continuations are removed), are not all
hex digits, or fewer than 4 remain. This includes: end of input, a line
terminator, white space, a separator, a second `u`, a sign, `0x`, a
backslash, a non-ASCII char or NUL among those 4 positions. A real line
terminator always ends the escape (the next line is not read into it), but a
continuation does not (§4.4).

The exception is always:

```
java.lang.IllegalArgumentException: Malformed \uxxxx encoding.
```

The message is exactly `Malformed \uxxxx encoding.`: a backslash, lower-case
`uxxxx`, and a final full stop. `getCause()` is `null`. `toString()` is
`java.lang.IllegalArgumentException: Malformed \uxxxx encoding.`. The class
is `java.lang.IllegalArgumentException` itself (superclass
`RuntimeException`), not a subclass. `load(Reader)` throws the same.

| Input | Result |
|---|---|
| `"k=\\u"`, `"k=\\u1"`, `"k=\\u12"`, `"k=\\u123"` | throws |
| `"k=\\u\x0A"`, `"k=\\u12\x0A"`, `"k=\\u123\x0D\x0A"`, `"k=\\u12\x0Aabcd"`, `"k=\\u12\x0A\x0A"` | throws |
| `"k=\\u12 "`, `"k=\\u12  x"` | throws |
| `"k=\\u12g4"`, `"k=\\uZZZZ"`, `"k=\\uG000"`, `"k=\\u000G"` | throws |
| `"k=\\u 123"`, `"k=\\u-123"`, `"k=\\u+123"`, `"k=\\u0x41"` | throws |
| `"k=\\uu0041"`, `"k=\\uuu0041"` | throws |
| `"k=\\u\\u0041"`, `"k=\\u00\\u41"` | throws |
| `"k=\\u00\xE91"`, `"k=\\u004\x00"` | throws |
| `"\\u12=v"`, `"\\uZZ=v"`, `"k\\u=v"`, `"k\\u004=1"`, `"k\\u004 1"`, `"k\\u004:1"`, `"k=1\\u004"` | throws |
| `"k=\\u12\\\x0A"`, `"k=\\u12\\\x0A  3"`, `"k=\\u12\\"`, `"k=\\u12\\\x0A\x0A"` | throws |
| `"k=\\U0041"` | `{1} "k"="U0041"` (no error: `\U` is not an escape) |
| `"#\\uZZZZ\x0Ak=v"` | `{1} "k"="v"` (no error: comment) |

**State after the exception (not a contract):** the load stops at the
logical line with the malformed escape. Pairs from earlier logical lines
remain in the `Properties` object; that line and later lines are not stored.
`"a=1\x0Ab=\\uZZZZ\x0Ac=3"` leaves `{1} "a"="1"`. Elasticsearch discards the
object when `load` throws, so only the exception matters to it.

## 7. Storing pairs: duplicates, `stringPropertyNames`, `getProperty` (`keys.jsh`, `errors.jsh`)

**Javadoc** (`stringPropertyNames`): returns "an unmodifiable set of keys from
this property list where the key and its corresponding value are strings",
plus default-list keys (none here: `new Properties()` has no defaults).
`getProperty` returns the value, or `null` if not found.

**Observed:**

- Each logical line with a key stores (key, value), replacing any earlier
  value for an equal key. **The last occurrence wins.** Keys are compared as
  exact strings after escape processing: case-sensitive, and `ab` equals
  `a\u0062`.
- `""` is an ordinary key: it is in `stringPropertyNames()` and
  `getProperty("")` returns its value.
- After a successful `load`, `stringPropertyNames()` holds every stored key,
  `size()` equals its size, and `getProperty` of a key not in the input is
  `null`. The returned set rejects `add` with
  `java.lang.UnsupportedOperationException` (message `null`).
- `load` adds to an existing object without clearing it (a pre-set `x=0`
  survives a load of `a=1`). Elasticsearch always starts from an empty
  object.

| Input | Result |
|---|---|
| `"k=1\x0Ak=2"` | `{1} "k"="2"` |
| `"k=1\x0Ak=2\x0Ak=3"` | `{1} "k"="3"` |
| `"k=1\x0Ak"`, `"k=1\x0Ak="` | `{1} "k"=""` |
| `"ab=1\x0Aa\\u0062=2"`, `"a\\u0062=1\x0Aab=2"` | `{1} "ab"="2"` |
| `"k=1\x0AK=2"` | `{2} "K"="2" "k"="1"` |
| `"=1\x0A=2"` | `{1} ""="2"` |
| `"k=1\x0A k = 2 "` | `{1} "k"="2 "` |

For `"=e\nk\nK=2\n\\ =sp"`: `stringPropertyNames().size()` is 4,
`getProperty("")` is `"e"`, `getProperty("k")` is `""`, `getProperty("K")`
is `"2"`, `getProperty(" ")` is `"sp"`, `getProperty("missing")` is `null`.

## 8. Exceptions: the complete list (`errors.jsh`)

| Cause | Exception and message |
|---|---|
| Malformed `\u` escape in a key or value (§6.1) | `java.lang.IllegalArgumentException: Malformed \uxxxx encoding.` |
| `load((InputStream) null)` | `java.lang.NullPointerException: inStream parameter is null` |
| `load((Reader) null)` | `java.lang.NullPointerException: reader parameter is null` |
| The stream's `read` throws an `IOException` | propagates out of `load` with its class and message unchanged (`java.io.IOException: boom`) |
| The stream's `read` throws an unchecked exception | propagates unchanged (`java.io.UncheckedIOException: java.io.IOException: unchecked`) |

**Observed: nothing in the input other than a malformed `\u` escape throws.**
No exception for: invalid UTF-8, BOMs, NUL and other control bytes, unpaired
surrogates from escapes, empty keys, duplicate keys, a dangling backslash at
the end of input, unknown escapes, or size (a 20000-char key with a
70000-char value loads; constructs straddling 8192-byte offsets behave the
same as elsewhere, `edge.jsh`).

When the stream throws, the pairs stored before it are not a contract: in the
probe, `"a=1\x0A"` had been delivered in full before the throw and the object
was still empty.

`load` leaves the stream open, positioned at its end (`available()` is 0 for
a `ByteArrayInputStream` afterwards).

## 9. What this means for plugin descriptors (`descriptor.jsh`)

All 120 `plugin-descriptor.properties` files in the 9.6.0 distribution load
to exactly the same pairs as a naive reading (skip empty lines and lines
starting with `#`, split every other line at its first `=`). They contain no
CR, no byte above 0x7E, no backslash, no BOM and no line ending in white
space. The keys used are `classname`, `deployment.target`, `description`,
`elasticsearch.version`, `extended.plugins`, `has.native.controller`,
`java.version`, `modulename`, `name`, `native.controller.enabled.settings`
and `version`.

A compatible reader must still implement the full format, because
third-party descriptors may use any of it. The rules most likely to matter
in practice:

- A file written with CR LF endings loads the same as one with LF.
- Trailing white space is kept in values: `version=9.6.0 ` gives `"9.6.0 "`.
- White space around `=` is allowed: `name = x` gives `name` = `x`.
- A UTF-8 file with non-ASCII text in, say, `description` yields one char
  per byte (mojibake), not an error.
- A UTF-8 BOM makes the first line's key start with `\u00EF\u00BB\u00BF`. If
  the first line is `name=x`, the key `name` is then absent and a key
  `\u00EF\u00BB\u00BFname` is present. If it is a `#` comment, the comment
  becomes a key (up to its first white space) with the rest as its value:
  `"\xEF\xBB\xBF# plugin descriptor file\x0Aname=x\x0A"` gives
  `{2} "name"="x" "\u00EF\u00BB\u00BF#"="plugin descriptor file"`.
- The only parse failure is `IllegalArgumentException: Malformed \uxxxx
  encoding.`, which Elasticsearch does not catch around `load`.
