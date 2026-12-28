# JDK `java.util` behaviour: behavioural spec

Scope: what `new Properties()` followed by `load(InputStream)` produces for
the bytes of a file, read back with `stringPropertyNames()` and
`getProperty(String)`. This is exactly how Elasticsearch 9.6.0 reads
`plugin-descriptor.properties` and `stable-plugin-descriptor.properties`:
it opens the file as a byte stream, calls `load(InputStream)` on a fresh
`Properties`, and copies every name from `stringPropertyNames()` with its
`getProperty` value into a map.

## Pinned JDK

All observations are of the JDK bundled with the Elasticsearch 9.6.0
distribution, `sources/es-dist/elasticsearch-9.6.0/jdk`
(`JAVA_RUNTIME_VERSION="27.0.1.1+4-22"`, Windows x86_64). See
`specs/jdk-net/README.md` for its full `release` file and `java -version`
output. The distribution has no `lib/src.zip`.

## Method and provenance

Method: **black-box observation plus public documentation**, written by a
research agent. Nothing here describes the internal structure of the JDK.

Sources consulted:

1. The observed behaviour of the pinned JDK, probed with its `jshell`. Every
   exact value in these documents comes from a probe in `probes/`.
2. The public Java SE 27 API Javadoc of `java.util.Properties` on
   docs.oracle.com (`load(Reader)`, `load(InputStream)`,
   `stringPropertyNames()`, `getProperty(String)`, and the class
   description). The SE 25 text of the same methods was also read and is
   identical in the parts quoted.
3. To learn which `Properties` calls Elasticsearch makes, and on what input:
   `server/src/main/java/org/elasticsearch/plugins/PluginDescriptor.java` of
   the pinned sources (AGPL side of the triple licence), and the 120 shipped
   descriptor files in the 9.6.0 distribution, read as data.

No JDK source code was read, neither `src.zip` nor online.

Where Javadoc and observation disagree, or observation adds a rule the
Javadoc does not state, `properties.md` says so explicitly; the observed
behaviour wins.

## Documents

| File | Contents |
|---|---|
| `properties.md` | Byte decoding (ISO 8859-1, no BOM, no UTF-8), white-space and line-terminator characters, natural and logical lines, blank and comment lines, line continuation (odd/even backslashes, blank and comment-looking continuation lines, end of input), key termination and the separator rule, values, escape sequences, malformed `\u` escapes, duplicate and empty keys, every exception class and message, and what this means for plugin descriptors |

## Conventions

- `probes/` holds the probe scripts and their raw outputs. `probes/run.sh NAME
  [jshell options]` runs `NAME.jsh` with the bundled `jshell` and writes
  `NAME.out.txt` (LF). Every `.jsh` file starts with `/open prelude.jsh`.
- A case line is `INPUT<TAB>RESULT`.
  - `INPUT` is the raw byte input in double quotes: bytes 0x20..0x7E stand
    for themselves, except `\` written `\\` and `"` written `\"`; every other
    byte is written `\xHH`. So `"k=a\\\x0Ab"` is the 6 bytes
    `6B 3D 61 5C 0A 62`.
  - `RESULT` is `{N}` (the number of names in `stringPropertyNames()`)
    followed by every `"key"="value"` pair from `getProperty`, sorted by key
    (UTF-16 code unit order). Output strings use the same quoting, but every
    UTF-16 unit outside 0x20..0x7E is written `\uXXXX`.
  - A thrown exception is `EX <class>: <getMessage()>`, followed by
    `partial=` and the contents the `Properties` object had afterwards.
- Every case is run three ways: `load(InputStream)` on a
  `ByteArrayInputStream`, `load(InputStream)` on a stream that returns at
  most one byte per `read` call, and `load(Reader)` on a `StringReader` over
  the ISO 8859-1 decoding of the same bytes. The printed result is the first;
  a `DIFF` line would follow if either of the others differed. None did: each
  probe ends with a summary line `-- N cases; ... differing ...: 0`.
- "Message" always means the exact `getMessage()` text.

| Probe | Covers |
|---|---|
| `decode.jsh` | bytes 0x80..0xFF and control bytes, UTF-8 sequences, UTF-8 and UTF-16 BOMs, which bytes are white space, `load(Reader)` with U+FEFF and with chars above U+00FF |
| `lines.jsh` | empty input, line terminators, comment lines, comments ending in a backslash, escapes inside comments, continuation (odd/even backslashes, leading white space, blank and comment-looking continuation lines, end of input, continuation inside the key), escapes split by a continuation |
| `keys.jsh` | the Javadoc examples, key termination, the one-separator rule, escaped separators, `\u`-escaped separators, empty keys, keys without value, value white space, all escape sequences, duplicate keys |
| `edge.jsh` | logical lines that are empty apart from continuations (the end-of-input quirk), continuation at end of input, long lines and 8192-byte boundaries, a 20000-byte key and 70000-byte value |
| `errors.jsh` | malformed `\u` escapes, the state after an exception, null arguments, I/O errors, stream position, `load` into a non-empty object, `stringPropertyNames()` / `getProperty` |
| `descriptor.jsh` | all 120 descriptor files shipped in the distribution, compared with a naive line split |

## Summary of the main facts

1. Bytes are ISO 8859-1: byte `b` becomes the char U+00`b`. UTF-8 sequences
   are not decoded (`C3 A9` gives two chars, U+00C3 U+00A9), and a UTF-8 BOM
   is not skipped: it becomes three chars at the start of the first key.
2. Line terminators are LF, CR and CR LF. White space is only space, tab and
   form feed; VT, NUL, U+001C..U+001F, U+0085 and U+00A0 are ordinary
   characters.
3. A comment is a logical line whose first non-white-space character is `#`
   or `!`. It ends at the end of its natural line; a trailing backslash does
   not continue it. `#` or `!` anywhere else is data.
4. A natural line ending in an odd number of backslashes continues: that
   backslash, the terminator and the next line's leading white space are
   removed. A blank next line ends the logical line instead.
5. The key ends at the first unescaped `=`, `:`, space, tab or form feed. Then
   white space, at most **one** `=` or `:`, and white space again are skipped;
   the rest, trailing white space included, is the value. A `\u`-escaped
   separator (`\u003d`) never ends a key.
6. Escapes: `\t` `\n` `\r` `\f`, `\uXXXX` (exactly four hex digits, either
   case); a backslash before any other character is dropped (`\b` is `b`,
   `\0` is `0`).
7. The only parse error is a malformed `\u` escape:
   `java.lang.IllegalArgumentException: Malformed \uxxxx encoding.`
   Anything else, including NUL bytes, unpaired surrogates and empty keys, is
   accepted silently.
8. Duplicate keys: the last one wins. An empty key (`=x`) is an ordinary key
   `""`. A key with nothing after it has the value `""`.
9. Quirk: a logical line that holds nothing but white space and continuation
   backslashes, at the very end of the input, produces the entry `""=""` when
   the input ends right after the backslash or right after one CR or LF
   following it (`"\\"`, `"\\\x0A"`, `"\\\x0D"`), but not when anything else
   follows (`"\\\x0D\x0A"`, `"\\\x0A "`). See `properties.md` §4.5.
10. All 120 descriptor files shipped with 9.6.0 use only the plain subset:
    ASCII, LF, `#` comments, `key=value` with no white space or backslashes.

## Open points

- Elasticsearch reports leftover keys as `"Unknown properties for plugin
  [<name>] in plugin descriptor: " + propsMap.keySet()`, where `propsMap` is
  the map built by `Collectors.toMap`, a `java.util.HashMap`. The order of
  that key list is `HashMap` iteration order over `String` keys, which is out
  of scope here and not specified.
