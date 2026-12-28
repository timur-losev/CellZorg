# JDK `java.io` data streams and `javax.crypto`: behavioural spec

Scope: the exact bytes and exceptions of a program that

1. writes a sequence of `writeInt`, `writeUTF` and `write(byte[])` calls
   through a `java.io.DataOutputStream`, and reads it back through a
   `java.io.DataInputStream` with `readInt`, `readUTF`, `readFully(byte[])`
   and `read()` (to detect the end of the stream);
2. derives a key with `SecretKeyFactory.getInstance("PBKDF2WithHmacSHA512")`
   from `new PBEKeySpec(char[] password, byte[] salt, int iterations,
   int keyBits)`;
3. encrypts and decrypts that byte sequence with
   `Cipher.getInstance("AES/GCM/NoPadding")`, a `SecretKeySpec(key, "AES")`,
   `GCMParameterSpec(128, iv12)` and `updateAAD(salt)`, writing through
   `javax.crypto.CipherOutputStream` and reading through
   `javax.crypto.CipherInputStream`.

The goal is that an implementer can reproduce these byte-exactly, including
every exception class and message a caller can observe.

## Pinned JDK

All observations are of the JDK bundled with the Elasticsearch 9.6.0
distribution, `sources/es-dist/elasticsearch-9.6.0/jdk`, Windows x86_64.
`java -version`:

```
openjdk version "27.0.1.1" 2026-11-17
OpenJDK Runtime Environment (build 27.0.1.1+4-22)
OpenJDK 64-Bit Server VM (build 27.0.1.1+4-22, mixed mode, sharing)
```

Its `release` file (`MODULES` line omitted; see `specs/jdk-net/README.md`):

```
IMPLEMENTOR="Oracle Corporation"
JAVA_RUNTIME_VERSION="27.0.1.1+4-22"
JAVA_VERSION="27.0.1.1"
JAVA_VERSION_DATE="2026-11-17"
LIBC="default"
OS_ARCH="x86_64"
OS_NAME="Windows"
SOURCE=".:git:03d8fb0da157"
```

The security provider of both `PBKDF2WithHmacSHA512` and `AES/GCM/NoPadding`
is `SunJCE` (default configuration, no `java.security` changes).

## Method and provenance

Method: **black-box observation plus public documentation**, written by a
research agent. Nothing here describes the internal structure of the JDK.

Sources consulted:

1. The observed behaviour of the pinned JDK, probed with its `jshell`. Every
   exact value in these documents comes from a probe in `probes/`.
2. The public Java SE 27 API Javadoc on docs.oracle.com:
   `java.io.DataInput` (class description "Modified UTF-8", `readUTF`,
   `readInt`, `readFully`), `java.io.DataOutputStream` (`writeUTF`,
   `writeInt`), `javax.crypto.spec.PBEKeySpec` (class description and the
   four-argument constructor), `javax.crypto.Cipher` (class description on
   AEAD, `doFinal`), `javax.crypto.CipherInputStream` and
   `javax.crypto.CipherOutputStream` (class descriptions, `read`, `close`,
   `flush`). The SE 25 text of `DataInput`, `DataOutputStream` and
   `PBEKeySpec` was also read and is identical in the parts quoted. The
   "JDK Providers" page (SE 25) was read for SunJCE notes and has nothing on
   these points.
3. Public standards, for the independent checks: RFC 8018 (PBKDF2), RFC 2104
   (HMAC), NIST SP 800-38D (GCM).
4. Independent implementations, to check the JDK's outputs: Python 3.11
   `hashlib.pbkdf2_hmac` and the Python `cryptography` package 49.0.0
   (`AESGCM`), run with `python -I`.

No JDK source code was read, neither `src.zip` (the distribution has none)
nor online. No Elasticsearch source was read for this spec.

Where Javadoc and observation disagree, or observation adds a rule the
Javadoc does not state, the documents say so explicitly; the observed
behaviour wins.

## Documents

| File | Contents |
|---|---|
| `data-streams.md` | `writeInt`/`readInt` byte order; `write(byte[])`, `readFully`, `read()` at the end; `writeUTF` modified UTF-8 for every char class, surrogate pairs and lone surrogates; the 65535-byte limit and its exception message; `readUTF` decoding, overlong forms, consumption, every malformed-input and end-of-stream exception with exact messages and byte positions |
| `crypto.md` | PBKDF2WithHmacSHA512: the function, how the `char[]` password becomes bytes, empty/null passwords, key lengths, argument errors, test vectors; AES/GCM: output layout, test vectors, `CipherOutputStream` equivalence, `CipherInputStream` failure behaviour (which call throws, exception class, message, cause) for wrong keys, tampering, short and over-long input |

## Conventions

- `probes/` holds the probe scripts and their raw outputs. `probes/run.sh NAME
  [jshell options]` runs `NAME.jsh` with the bundled `jshell` and writes
  `NAME.out.txt` (LF). Every `.jsh` file starts with `/open prelude.jsh`.
- Bytes are written as lowercase hex; in the documents a space inside a hex
  string is only for reading.
- Strings are written in double quotes; every UTF-16 unit outside 0x20..0x7E
  is written `\uXXXX`, `\` as `\\` and `"` as `\"`.
- An exception is written `EX <class>: <message>` in probe outputs, where
  `<message>` is the quoted `getMessage()` or `null`, followed by
  `/ cause <class>: <message>` for each element of the cause chain. "Message"
  always means the exact `getMessage()` text.
- The two Python scripts are independent checks, not probes of the JDK:
  `python -I pbkdf2_check.py pbkdf2.out.txt > pbkdf2_check.out.txt` and
  `python -I gcm_check.py gcm.out.txt > gcm_check.out.txt`.

| Probe | Covers |
|---|---|
| `write.jsh` | `writeInt`, `write(byte[])`, `writeUTF` for every char class, surrogates, the 65535-byte limit, the exception message, stream state after the exception, `writeUTF(null)`, a complete sequence |
| `read.jsh` | `readUTF` on valid, overlong, malformed and truncated input (also through one-byte reads), stream consumption, `readInt` and `readFully` at the end, `read()` at the end, round trip of every char U+0000..U+FFFF |
| `pbkdf2.jsh` | PBKDF2WithHmacSHA512 for 14 passwords × 2 salts × 2 iteration counts × 2 key lengths, other key lengths, HMAC zero-padding, null password, argument errors |
| `pbkdf2_check.py` | re-derives every `pbkdf2.jsh` vector with `hashlib` under five candidate password encodings |
| `gcm.jsh` | AES/GCM vectors, `CipherOutputStream` vs `doFinal`, `CipherInputStream` decryption under wrong key, tampering, short input, trailing bytes, one-shot `doFinal` failures, key-length and AAD errors, PBKDF2 + GCM end to end |
| `gcm_check.py` | re-computes every `gcm.jsh` vector with `cryptography`'s `AESGCM`, and the end-to-end PBKDF2 keys with `hashlib` |

## Summary of the main facts

1. `writeInt` is 4 bytes big-endian. `writeUTF` is a 2-byte big-endian
   unsigned byte count followed by modified UTF-8: U+0001..U+007F one byte,
   U+0000 and U+0080..U+07FF two bytes (U+0000 is `c0 80`), U+0800..U+FFFF
   three bytes; each UTF-16 unit is encoded on its own, so a supplementary
   char is two 3-byte groups (`ed a0 bd ed b8 80` for U+1F600) and lone
   surrogates are encoded like any other char.
2. Encoded length over 65535 bytes: `java.io.UTFDataFormatException:
   encoded string (<first 8 units>...<last 8 units>) too long: <N> bytes`,
   and nothing is written.
3. `readUTF` reads all declared bytes first, then decodes; it accepts raw
   `00`, overlong forms and unpaired surrogates. Errors are
   `java.io.UTFDataFormatException` with `malformed input around byte P`
   (invalid first byte at offset `P`, or bad continuation in a group starting
   at `P - 2`; offsets exclude the 2-byte prefix) or `malformed input:
   partial character at end`. A stream that ends early gives
   `java.io.EOFException` with message `null`; so do `readInt` and
   `readFully` at the end. `read()` returns `-1`.
4. PBKDF2WithHmacSHA512 is RFC 8018 PBKDF2 with HMAC-SHA512 over the
   **UTF-8** bytes of the password (unpaired surrogates become `?`), not the
   low 8 bits the `PBEKeySpec` Javadoc describes. The empty password is
   accepted; `null` equals empty. Key length is `floor(keyBits / 8)` bytes.
5. AES/GCM output is ciphertext (same length as the plaintext) followed by
   the 16-byte tag. Writing through `CipherOutputStream` and closing gives
   the same bytes as one-shot `doFinal`.
6. Decrypting through `DataInputStream(CipherInputStream(...))` with a wrong
   key, wrong AAD/IV, any tampering, truncation or trailing bytes: the first
   read call throws `java.io.IOException` with message
   `javax.crypto.AEADBadTagException: Tag mismatch` and cause
   `javax.crypto.AEADBadTagException` (`Tag mismatch`); for input shorter
   than 16 bytes the text is `Input data too short to contain an expected
   tag length of 16bytes`. Further `read()` calls return `-1` and `close()`
   succeeds. This contradicts the `CipherInputStream` Javadoc, which says
   integrity failures may not be reported.

## Open points

- Only the default `SunJCE` provider configuration of the pinned JDK was
  observed. A FIPS or otherwise reconfigured provider list may behave
  differently (for example on empty passwords); that is out of scope.
- Messages of the JVM's "helpful NullPointerException" texts are recorded
  but should not be treated as a contract.
