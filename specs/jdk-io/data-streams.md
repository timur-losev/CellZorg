# `java.io.DataOutputStream` / `DataInputStream`: bytes and exceptions

Pinned JDK, method and notation: see `README.md`. Bytes are written as
lowercase hex; a space inside a hex string is only for reading and stands for
nothing. Strings are written in double quotes with every UTF-16 unit outside
0x20..0x7E as `\uXXXX`.

"Javadoc" means the Java SE 27 API documentation of `java.io.DataInput`,
`java.io.DataOutput` and `java.io.DataOutputStream`. Each rule says whether
the Javadoc states it (**Javadoc**), the observed behaviour adds to it
(**Observed, beyond Javadoc**), or they differ (**Observed, differs**).

The program shape this document covers: a `DataOutputStream` over some byte
sink receives a sequence of `writeInt(int)`, `writeUTF(String)` and
`write(byte[])` calls; later a `DataInputStream` over the same bytes reads them
back with `readInt()`, `readUTF()`, `readFully(byte[])`, and finally `read()`
to detect the end of the stream. The streams add no framing of their own: the
bytes on disk are exactly the concatenation of what each call writes.

## 1. `writeInt` / `readInt` (`write.jsh`, `read.jsh`)

**Javadoc:** `writeInt(v)` writes "four bytes, high byte first", i.e. the
two's-complement value big-endian. `readInt()` reads four bytes the same way.

| `writeInt` argument | bytes |
|---|---|
| `0` | `00000000` |
| `1` | `00000001` |
| `-1` | `ffffffff` |
| `128` | `00000080` |
| `65536` | `00010000` |
| `305419896` (0x12345678) | `12345678` |
| `-2147483648` | `80000000` |
| `2147483647` | `7fffffff` |

`readInt` at the end of the stream, with 0, 1, 2 or 3 bytes left:
**Javadoc** `EOFException`; **Observed** the class is exactly
`java.io.EOFException`, `getMessage()` is `null`, there is no cause, and the
partial bytes are consumed (the stream is at its end afterwards).

## 2. `write(byte[])` / `readFully(byte[])` / `read()` (`write.jsh`, `read.jsh`)

- `write(b)` writes the bytes of `b` with no length prefix; `write(new
  byte[0])` writes nothing. (**Javadoc**, `FilterOutputStream` /
  `DataOutput`.)
- `readFully(b)` fills `b` completely. With fewer than `b.length` bytes left
  it throws `java.io.EOFException` with `getMessage()` `null` (**Observed,
  beyond Javadoc** for the message). The bytes that were available have been
  copied into the start of `b` and consumed:

  | input left | call | result | `b` afterwards |
  |---|---|---|---|
  | (none) | `readFully(byte[4])` | `EOFException`, message `null` | unchanged |
  | `01` | `readFully(byte[4])` | `EOFException`, message `null` | `01` then unchanged |
  | `010203` | `readFully(byte[4])` | `EOFException`, message `null` | `010203` then unchanged |
  | `01020304` | `readFully(byte[4])` | ok | `01020304` |
  | anything, even nothing | `readFully(byte[0])` | ok, nothing consumed | |

- `readFully(null)` throws `java.lang.NullPointerException` (**Javadoc**),
  message `Cannot read the array length because "b" is null` (a JVM
  "helpful NullPointerException" text; do not rely on it).
- `read()` at the end of the stream returns `-1`, and keeps returning `-1` on
  every further call; `read(byte[4])` and `read(byte[0])` at the end also
  return `-1` (**Observed**; `read(byte[0])` returning `-1` rather than `0` at
  the end is a property of the underlying `ByteArrayInputStream`).

## 3. `writeUTF`: modified UTF-8 (`write.jsh`)

### 3.1 Layout

**Javadoc:** first a two-byte length "as if by the `writeShort` method"
(big-endian, high byte first) giving the number of **bytes** that follow (not
the number of chars), then each char of the string in modified UTF-8.

So the encoding is: `len_hi len_lo` followed by `len` bytes, `len` an
unsigned 16-bit value 0..65535. The empty string is `0000`.

### 3.2 Each UTF-16 unit is encoded on its own

**Javadoc:** a char (one UTF-16 code unit) is encoded as

| char | bytes | bit layout |
|---|---|---|
| U+0001..U+007F | 1 | `0xxxxxxx` (bits 6-0) |
| U+0000 and U+0080..U+07FF | 2 | `110xxxxx 10xxxxxx` (bits 10-6, 5-0) |
| U+0800..U+FFFF | 3 | `1110xxxx 10xxxxxx 10xxxxxx` (bits 15-12, 11-6, 5-0) |

and "supplementary characters are represented in the form of surrogate
pairs": the string's two surrogate code units are encoded separately, each as
a 3-byte group (this is the CESU-8 form, never the 4-byte UTF-8 form).

**Observed, beyond Javadoc:** the encoding works on UTF-16 units with no
regard to pairing. A lone high or low surrogate, or a pair in the wrong
order, is encoded like any other char in U+0800..U+FFFF; nothing is replaced
and nothing is rejected.

| string | `writeUTF` bytes |
|---|---|
| `""` | `0000` |
| `"a"` | `0001 61` |
| `"abc"` | `0003 616263` |
| `"\u0000"` | `0002 c080` |
| `"\u0001"` | `0001 01` |
| `"\u007F"` | `0001 7f` |
| `"\u0080"` | `0002 c280` |
| `"\u00E9"` | `0002 c3a9` |
| `"\u07FF"` | `0002 dfbf` |
| `"\u0800"` | `0003 e0a080` |
| `"\u20AC"` | `0003 e282ac` |
| `"\uD7FF"` | `0003 ed9fbf` |
| `"\uE000"` | `0003 ee8080` |
| `"\uFEFF"` | `0003 efbbbf` |
| `"\uFFFD"` | `0003 efbfbd` |
| `"\uFFFF"` | `0003 efbfbf` |
| `"\uD83D\uDE00"` (U+1F600) | `0006 eda0bd edb880` |
| `"\uD800\uDC00"` (U+10000) | `0006 eda080 edb080` |
| `"\uDBFF\uDFFF"` (U+10FFFF) | `0006 edafbf edbfbf` |
| `"\uD800"` (lone high) | `0003 eda080` |
| `"\uDBFF"` | `0003 edafbf` |
| `"\uDC00"` (lone low) | `0003 edb080` |
| `"\uDFFF"` | `0003 edbfbf` |
| `"a\uD800b"` | `0005 61 eda080 62` |
| `"\uDC00\uD800"` (reversed pair) | `0006 edb080 eda080` |
| `"\uDE00\uD83D"` | `0006 edb880 eda0bd` |
| `"h\u00E9llo"` | `0006 68 c3a9 6c6c6f` |
| `"\u043F\u0430\u0440\u043E\u043B\u044C"` ("пароль") | `000c d0bf d0b0 d180 d0be d0bb d18c` |
| `"a\u0000b"` | `0004 61 c080 62` |
| `"x\u00E9\u20AC\uD83D\uDE00\u0000y"` | `000f 78 c3a9 e282ac eda0bd edb880 c080 79` |

Consequences: the encoded bytes never contain `00`, never contain
`f0`..`ff`, and for a string without U+0000 and without surrogates they equal
the standard UTF-8 encoding.

### 3.3 The 65535-byte limit

**Javadoc:** `UTFDataFormatException` "if the modified UTF-8 encoding of
`str` would exceed 65535 bytes in length".

**Observed:**

- The limit is on the encoded byte count, exactly: 65535 bytes is accepted
  (length prefix `ffff`), 65536 is rejected.

  | string | encoded bytes | result |
  |---|---|---|
  | `"a"` × 65535 | 65535 | ok, `ffff 6161...` (65537 bytes in all) |
  | `"a"` × 65536 | 65536 | exception |
  | `"\u0080"` × 32767 | 65534 | ok, prefix `fffe` |
  | `"\u0080"` × 32768 | 65536 | exception |
  | `"\u0000"` × 32767 | 65534 | ok, prefix `fffe` |
  | `"\u0000"` × 32768 | 65536 | exception |
  | `"\u0800"` × 21845 | 65535 | ok |
  | `"\u0800"` × 21846 | 65538 | exception |
  | U+1F600 × 10922 (21844 chars) | 65532 | ok, prefix `fffc` |
  | U+1F600 × 10923 | 65538 | exception |
  | `"a"` × 65533 + `"\u00E9"` | 65535 | ok |
  | `"a"` × 65534 + `"\u00E9"` | 65536 | exception |
  | `"a"` × 65532 + `"\u20AC"` | 65535 | ok |
  | `"a"` × 65533 + `"\u20AC"` | 65536 | exception |

- The exception is `java.io.UTFDataFormatException` (a subclass of
  `IOException`), with no cause.
- **Observed, beyond Javadoc — nothing is written** when the exception is
  thrown: neither the length prefix nor any byte of the string, and
  `size()` is unchanged. The stream stays usable: `writeInt(7)`, a failing
  `writeUTF("a" × 65536)`, then `writeUTF("z")` produce exactly
  `00000007 0001 7a`.
- **Observed, beyond Javadoc — the message** is

  ```
  encoded string (<first 8 units>...<last 8 units>) too long: <N> bytes
  ```

  where `<first 8 units>` are the string's first 8 UTF-16 units and
  `<last 8 units>` its last 8, inserted raw (not escaped), `...` three
  literal dots, and `<N>` the decimal modified-UTF-8 length of the **whole**
  string. A string that exceeds the limit has at least 21846 chars, so it is
  always abbreviated this way. The cut is by UTF-16 unit, so it can split a
  surrogate pair. Observed messages:

  | string | `getMessage()` |
  |---|---|
  | `"a"` × 65536 | `"encoded string (aaaaaaaa...aaaaaaaa) too long: 65536 bytes"` |
  | `"a"` × 70000 | `"encoded string (aaaaaaaa...aaaaaaaa) too long: 70000 bytes"` |
  | `"a"` × 65534 + `"\u00E9"` | `"encoded string (aaaaaaaa...aaaaaaa\u00E9) too long: 65536 bytes"` |
  | `"\u00E9"` + `"a"` × 65534 | `"encoded string (\u00E9aaaaaaa...aaaaaaaa) too long: 65536 bytes"` |
  | `"0123456789"` + `"\u20AC"` × 30000 | `"encoded string (01234567...\u20AC\u20AC\u20AC\u20AC\u20AC\u20AC\u20AC\u20AC) too long: 90010 bytes"` |
  | `"\uD83D\uDE00\u00E9"` + `"b"` × 70000 | `"encoded string (\uD83D\uDE00\u00E9bbbbb...bbbbbbbb) too long: 70008 bytes"` |
  | `"abcdefg\uD83D\uDE00"` + `"c"` × 70000 | `"encoded string (abcdefg\uD83D...cccccccc) too long: 70013 bytes"` |
  | `"c"` × 70000 + `"\uD83D\uDE00abcdefg"` | `"encoded string (cccccccc...\uDE00abcdefg) too long: 70013 bytes"` |
  | `"\u0000"` × 40000 | `"encoded string (\u0000\u0000\u0000\u0000\u0000\u0000\u0000\u0000...\u0000\u0000\u0000\u0000\u0000\u0000\u0000\u0000) too long: 80000 bytes"` |

  (In the table, `\uXXXX` is the probe notation for the raw char in the
  message.)
- `writeUTF(null)` throws `java.lang.NullPointerException` (message
  `Cannot invoke "String.length()" because "str" is null`, a JVM helpful-NPE
  text) and writes nothing.

## 4. `readUTF` (`read.jsh`)

### 4.1 Reading order and consumption

**Javadoc:** two bytes are read as an unsigned 16-bit big-endian value, the
*UTF length*, "the number of additional bytes to be read"; those bytes are
then decoded in groups.

**Observed, beyond Javadoc:** the length and then **all** UTF-length bytes
are read from the stream before any decoding error is reported. After a
`UTFDataFormatException` the stream is positioned exactly after the declared
`2 + length` bytes; bytes beyond the declared length are never touched (they
are left for the next read even when the error is "partial character at
end"). After an `EOFException` the stream is at its end.

| input | result | bytes left afterwards |
|---|---|---|
| `0001 616263` | `"a"` | 2 |
| `0000 61` | `""` | 1 |
| `0001 c280` | `UTFDataFormatException` (partial character) | 1 |
| `0002 e0a080` | `UTFDataFormatException` (partial character) | 1 |

Every case gave the same result over a stream that returns one byte per
`read` call (`-- 87 readUTF cases; results differing with one-byte reads: 0`).

### 4.2 Decoding valid input

**Javadoc:** group by the first byte: `0xxxxxxx` is one byte, the char
`b`; `110xxxxx` takes one more byte `b` and gives
`((a & 0x1F) << 6) | (b & 0x3F)`; `1110xxxx` takes two more bytes and gives
`((a & 0x0F) << 12) | ((b & 0x3F) << 6) | (c & 0x3F)`. The chars are
concatenated in order.

**Observed, beyond Javadoc:**

- Every output of `writeUTF` decodes back to the same string; checked for
  every one-char string U+0000..U+FFFF (all 65536 round-trip) and for all
  strings in §3.2.
- A raw `00` byte is accepted and gives U+0000 (`0001 00` gives `"\u0000"`),
  although `writeUTF` never produces it.
- Overlong (non-shortest) forms are accepted and decoded by the formulas,
  with no check: `0002 c081` gives `"\u0001"`, `0002 c1bf` gives `"\u007F"`,
  `0002 c0af` gives `"/"`, `0003 e08080` gives `"\u0000"`, `0003 e081bf`
  gives `"\u007F"`, `0003 e09fbf` gives `"\u07FF"`.
- Surrogates are not checked: `0003 eda080` gives the lone `"\uD800"`,
  `0003 edb080` the lone `"\uDC00"`, `0006 edb880 eda0bd` the reversed pair
  `"\uDE00\uD83D"`, and `0006 eda0bd edb880` the pair `"\uD83D\uDE00"`.

### 4.3 Malformed input: `UTFDataFormatException`

**Javadoc:** a group whose first byte matches `10xxxxxx` or `1111xxxx`, a
2- or 3-byte group that runs past the UTF length, or a continuation byte
that does not match `10xxxxxx`, throws `UTFDataFormatException`.

**Observed:** the class is exactly `java.io.UTFDataFormatException`, with no
cause. There are exactly two messages. Positions are 0-based offsets into
the UTF bytes, i.e. **not counting the 2-byte length prefix**. Groups are
examined left to right and the first problem found is reported:

1. **Invalid first byte** (`80`..`bf` or `f0`..`ff` as the first byte of a
   group): message `malformed input around byte P`, with `P` the offset of
   that byte. This is checked before anything else for the group, so an
   invalid byte at the very end is reported this way, not as a partial
   character.
2. **Group runs past the UTF length** (a `110xxxxx` byte at offset `p` with
   `p + 2 > length`, or a `1110xxxx` byte with `p + 3 > length`): message
   `malformed input: partial character at end`, with no position. This is
   checked before the continuation bytes, so it wins even when the bytes
   that are present are not continuation bytes (`0003 61 e2 41`,
   `0002 e2 41`).
3. **Bad continuation byte** (a byte of the group after the first does not
   match `10xxxxxx`): message `malformed input around byte P`, with
   `P = p + 2` where `p` is the offset of the group's first byte — for a
   2-byte group as well as for a 3-byte group, and whichever continuation
   byte is the bad one.

The standard UTF-8 4-byte form (`f0`..`f7` first byte) is invalid by rule 1.

| input (length prefix, space, bytes) | `getMessage()` |
|---|---|
| `0004 f09f9880` | `malformed input around byte 0` |
| `0001 80`, `0001 bf`, `0001 f0`, `0001 f7`, `0001 f8`, `0001 ff` | `malformed input around byte 0` |
| `0002 f080` | `malformed input around byte 0` |
| `0003 618062` | `malformed input around byte 1` |
| `0002 61f0` | `malformed input around byte 1` |
| `0004 616263f0` | `malformed input around byte 3` |
| `0005 6162636480` | `malformed input around byte 4` |
| `000a 61626364656667686980` | `malformed input around byte 9` |
| `0004 c280 80 61` | `malformed input around byte 2` |
| `0005 e282ac 80 61` | `malformed input around byte 3` |
| `0007 e282ac e282ac ff` | `malformed input around byte 6` |
| `0003 61 80 c2` | `malformed input around byte 1` |
| `0004 80 e0 41 41` | `malformed input around byte 0` |
| `0002 c241`, `0002 c2c2`, `0002 c2ff`, `0002 c200` | `malformed input around byte 2` |
| `0003 e04180`, `0003 e08041`, `0003 e0c080` | `malformed input around byte 2` |
| `0003 61c241` | `malformed input around byte 3` |
| `0004 61c24162` | `malformed input around byte 3` |
| `0005 6162e04180`, `0005 6162e08041` | `malformed input around byte 4` |
| `0006 616263e08041`, `0006 616263e04180` | `malformed input around byte 5` |
| `0006 c3a9 c3a9 c241` | `malformed input around byte 6` |
| `0008 e282ac 61 e282 41 62` | `malformed input around byte 6` |
| `0003 c241c2`, `0003 c2c2c2` | `malformed input around byte 2` |
| `0001 c2`, `0002 61c2`, `0001 e0`, `0002 e0a0`, `0003 6162e0`, `0004 6162e0a0` | `malformed input: partial character at end` |
| `0005 c3a9 c3a9 c2`, `0003 c3a9 e2`, `0004 c3a9 e282`, `0007 e282ac e282ac c2` | `malformed input: partial character at end` |
| `0003 61 e2 41`, `0002 e241` | `malformed input: partial character at end` |
| `0001 c280` (the `80` is beyond the length) | `malformed input: partial character at end` |
| `0002 e0a080`, `0004 6162e0a080` (last byte beyond the length) | `malformed input: partial character at end` |

### 4.4 End of stream: `EOFException`

**Javadoc:** "If end of file is encountered at any time during this entire
process, then an `EOFException` is thrown."

**Observed:** the class is exactly `java.io.EOFException`, `getMessage()` is
`null`, no cause, whether the stream ends inside the 2-byte length or inside
the declared bytes. Since all declared bytes are read before decoding
(§4.1), a stream that ends early gives `EOFException` even if the bytes that
are present are malformed.

| input | result |
|---|---|
| (empty) | `EOFException`, message `null` |
| `00` | `EOFException`, message `null` |
| `0001` | `EOFException`, message `null` |
| `0005 616263` | `EOFException`, message `null` |
| `ffff` | `EOFException`, message `null` |
| `ffff 61` | `EOFException`, message `null` |
| `0003 c3a9` | `EOFException`, message `null` |
| `0005 80` | `EOFException`, message `null` |
| `0005 c241` | `EOFException`, message `null` |
| `0005 f09f9880` | `EOFException`, message `null` |

## 5. A complete sequence (`write.jsh`, `read.jsh`)

`writeInt(3); writeUTF("k\u00E9y"); write({00,01,02,03,04,05,06,07,08,09});
writeInt(-2)` produces the 24 bytes

```
00000003 0004 6bc3a979 00010203040506070809 fffffffe
```

and reading them back with `readInt(); readUTF(); readFully(byte[10]);
readInt(); read()` gives `3`, `"k\u00E9y"`, `00010203040506070809`, `-2`,
`-1`. The same 24 bytes are the plaintext used in `crypto.md`.

## 6. Exceptions: the complete list

| call | condition | class | `getMessage()` | cause |
|---|---|---|---|---|
| `writeUTF` | encoded length > 65535 | `java.io.UTFDataFormatException` | `encoded string (<8 units>...<8 units>) too long: <N> bytes` | none |
| `writeUTF(null)` | | `java.lang.NullPointerException` | JVM helpful-NPE text | none |
| `readUTF` | invalid first byte at offset `P` | `java.io.UTFDataFormatException` | `malformed input around byte P` | none |
| `readUTF` | group past the declared length | `java.io.UTFDataFormatException` | `malformed input: partial character at end` | none |
| `readUTF` | bad continuation, group starting at `p` | `java.io.UTFDataFormatException` | `malformed input around byte <p+2>` | none |
| `readUTF` | stream ends inside length or bytes | `java.io.EOFException` | `null` | none |
| `readInt` | fewer than 4 bytes left | `java.io.EOFException` | `null` | none |
| `readFully(b)` | fewer than `b.length` bytes left | `java.io.EOFException` | `null` | none |
| `readFully(null)` | | `java.lang.NullPointerException` | JVM helpful-NPE text | none |
| `read()` | end of stream | no exception, returns `-1` | | |
