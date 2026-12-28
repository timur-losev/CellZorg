# `javax.crypto`: PBKDF2-HMAC-SHA512 and AES/GCM through cipher streams

Pinned JDK, method and notation: see `README.md`. Bytes are lowercase hex.
Strings are written in double quotes with every UTF-16 unit outside
0x20..0x7E as `\uXXXX`. An exception is written
`<class>: <getMessage()>`, and its cause as `cause <class>: <getMessage()>`.

"Javadoc" means the Java SE 27 API documentation of the classes named. Each
rule says whether the Javadoc states it (**Javadoc**), the observed behaviour
adds to it (**Observed, beyond Javadoc**), or they differ (**Observed,
differs**). The provider of both algorithms in the pinned JDK is `SunJCE`
(printed by both probes).

The program shape this document covers:

1. `SecretKeyFactory.getInstance("PBKDF2WithHmacSHA512")
   .generateSecret(new PBEKeySpec(password, salt, iterations, keyBits))
   .getEncoded()` derives the key bytes from a `char[]` password.
2. `Cipher.getInstance("AES/GCM/NoPadding")`, `init(mode,
   new SecretKeySpec(key, "AES"), new GCMParameterSpec(128, iv))` with a
   12-byte `iv`, then `updateAAD(salt)` before any data.
3. Encryption: a `DataOutputStream` over a `CipherOutputStream` over a
   `ByteArrayOutputStream`, written with the calls of `data-streams.md`, then
   closed. Decryption: `new DataInputStream(new CipherInputStream(new
   ByteArrayInputStream(bytes), cipher))`, read with `readInt`, `readUTF`,
   `readFully`, `read`.

## 1. PBKDF2WithHmacSHA512 (`pbkdf2.jsh`, `pbkdf2_check.py`)

### 1.1 The function

**Observed:** the derived key is exactly PBKDF2 as defined in RFC 8018
(PKCS #5 v2.1) §5.2, with PRF = HMAC-SHA512 (hLen 64 bytes), password `P` =
the bytes of §1.2, salt `S` = the salt bytes as given, iteration count `c` =
`iterations`, and derived-key length `dkLen = floor(keyBits / 8)` bytes. All
130 vectors produced by the probe are reproduced by Python's
`hashlib.pbkdf2_hmac("sha512", P, S, c, dkLen)` (`pbkdf2_check.out.txt`: `--
130 vectors; reproduced by at least one candidate: 130`, and the UTF-8
candidate of §1.2 is among the matches in every one of them).

- `getEncoded()` returns `dkLen` bytes; `getAlgorithm()` is
  `PBKDF2WithHmacSHA512`, `getFormat()` is `RAW`.
- Key lengths above 512 bits use further PBKDF2 blocks as in RFC 8018
  (520 and 1024 bits checked); a shorter key is a prefix of a longer one.
- **Observed, beyond Javadoc:** a `keyBits` that is not a multiple of 8 is
  rounded **down** to whole bytes: 9 and 15 bits give 1 byte, 100 bits give
  12 bytes, and 1..7 bits give a zero-length key (no exception).

### 1.2 How the `char[]` password becomes bytes

**Javadoc** (`PBEKeySpec` class description): "the PBE mechanism defined in
PKCS #5 looks at only the low order 8 bits of each character ... a secret
key factory for PKCS #5 will construct a PBE key from only the low order 8
bits of each password character".

**Observed, differs:** for `PBKDF2WithHmacSHA512` the password bytes are the
**UTF-8** encoding of the password chars, read as UTF-16:

- a well-formed surrogate pair becomes the 4-byte UTF-8 form of its code
  point (not two 3-byte groups);
- every **unpaired** surrogate (lone high, lone low, high at the end) becomes
  the single byte `3f` (`?`);
- U+0000 becomes the byte `00`;
- no BOM, no terminator, no length prefix.

The candidates tried for every vector were: UTF-8 with unpaired surrogates
as `?`; UTF-8 with unpaired surrogates as U+FFFD (`efbfbd`); each UTF-16
unit encoded on its own (CESU-8, surrogates as `ed xx xx`); the low 8 bits
of each unit; UTF-16BE. Only the first matches all vectors. Decisive cases:
`"\u00E9"`, `"\u0100"`, `"\u20AC"` and `"пароль"` rule out the low-8-bits and
UTF-16BE readings; `"\uD83D\uDE00"` rules out CESU-8; `"\uD800"`,
`"a\uD800b"` and `"a\uDC00b"` match only the `?` replacement (and
`"a\uD800b"` and `"a\uDC00b"` derive identical keys).

| password | bytes fed to HMAC |
|---|---|
| `""` | (none) |
| `"password"` | `70617373776f7264` |
| `"\u00E9"` (é) | `c3a9` |
| `"p\u00E9"` | `70c3a9` |
| `"\u0100"` | `c480` |
| `"\u20AC"` | `e282ac` |
| `"\u043F\u0430\u0440\u043E\u043B\u044C"` (пароль) | `d0bfd0b0d180d0bed0bbd18c` |
| `"\uD83D\uDE00"` (U+1F600) | `f09f9880` |
| `"\uD800"` | `3f` |
| `"a\uD800b"`, `"a\uDC00b"` | `613f62` |
| `"\u0000"` | `00` |
| `"a\u0000"` | `6100` |

A consequence of HMAC itself (RFC 2104 pads a key shorter than the block
with zero bytes), not of the JDK: a password and the same password followed
by U+0000 chars derive the same key. Observed: `""`, `"\u0000"` and a `null`
password give the same key; so do `"a"`, `"a\u0000"` and `"a\u0000\u0000"`.

### 1.3 Empty and null passwords

- **Observed:** the empty password (`new char[0]`) is accepted; no
  exception, and the key is PBKDF2 with an empty `P`.
- **Javadoc:** "An empty char[] is used if null is specified for
  `password`." **Observed:** a `null` password gives the same key as the
  empty one.
- **Javadoc:** `password` and `salt` are cloned by the constructor.
  **Observed:** overwriting the caller's `char[]` after constructing the
  `PBEKeySpec` does not change the derived key.

### 1.4 Test vectors

All derived with `PBKDF2WithHmacSHA512`; each 128-bit key is the first half
of the 256-bit key with the same inputs. Salts:

- `S16` = `000102030405060708090a0b0c0d0e0f`
- `S32` = `a1b2c3d4e5f60718293a4b5c6d7e8f90112233445566778899aabbccddeeff00`

| password | salt | iterations | bits | derived key |
|---|---|---|---|---|
| `""` | S16 | 10000 | 128 | `bf51b75f40bfee926cb4f29c6cb9d0eb` |
| `""` | S16 | 10000 | 256 | `bf51b75f40bfee926cb4f29c6cb9d0ebe643a571d2938109a3c3e774c87d05dc` |
| `""` | S16 | 210000 | 128 | `461502770aca7bc6ddd0dcc1adb20ee7` |
| `""` | S16 | 210000 | 256 | `461502770aca7bc6ddd0dcc1adb20ee7b6a1fe046a6fc772ef19388d30179df7` |
| `""` | S32 | 10000 | 256 | `e8847db06c464b936f854829045224fea4909db7d101d499eed63db365af5f8a` |
| `""` | S32 | 210000 | 256 | `07890420219a28c0187ff2c7223dc6cf24c3f7e1be703e8eca06659b5d5364bf` |
| `"password"` | S16 | 10000 | 128 | `5e5984ca905a5524238b359871c12dc2` |
| `"password"` | S16 | 10000 | 256 | `5e5984ca905a5524238b359871c12dc2203693181c65804017e8c5ffc00735f3` |
| `"password"` | S16 | 210000 | 128 | `c8e9fc7a817ef00216d2553adf4f34e4` |
| `"password"` | S16 | 210000 | 256 | `c8e9fc7a817ef00216d2553adf4f34e4a4106c099cb82f9672a53df33263244b` |
| `"password"` | S32 | 10000 | 256 | `b7364da4273cbeb6a91beb711a479bf55dd5bc805bc2153385e47f20e7b64f1d` |
| `"password"` | S32 | 210000 | 256 | `2a72412ae81c8ac1cbce58ff08c0083806f5384fd508ddbd422fec91ce56e4e6` |
| `"\u00E9"` | S16 | 10000 | 128 | `ab73d1b44cf4c6f5a65dc85edd62d102` |
| `"\u00E9"` | S16 | 10000 | 256 | `ab73d1b44cf4c6f5a65dc85edd62d102677ded4d11c8f96775380cc78585e8a9` |
| `"\u00E9"` | S16 | 210000 | 256 | `09a24fe53a0a888e553abc30c8f84886cace6e14519807e2b5427e23a3e586d7` |
| `"\u043F\u0430\u0440\u043E\u043B\u044C"` | S16 | 10000 | 128 | `37ebffdc829bd062dd27fdd60c32b7b0` |
| `"\u043F\u0430\u0440\u043E\u043B\u044C"` | S16 | 10000 | 256 | `37ebffdc829bd062dd27fdd60c32b7b099519fdfdd329a7cf35888cae9c58206` |
| `"\u043F\u0430\u0440\u043E\u043B\u044C"` | S16 | 210000 | 128 | `8745a140c049c334402624ffb175871f` |
| `"\u043F\u0430\u0440\u043E\u043B\u044C"` | S16 | 210000 | 256 | `8745a140c049c334402624ffb175871f6bb3eedcc6da10c6b045c8e16406cc0f` |
| `"\u043F\u0430\u0440\u043E\u043B\u044C"` | S32 | 210000 | 256 | `26e53833b1d17773c819569bcd6e0d4d6dcab52963641ff5a3b0ff0bc274e825` |
| `"\uD83D\uDE00"` | S16 | 10000 | 128 | `481a6452386d69f9b884a3a103eadb84` |
| `"\uD83D\uDE00"` | S16 | 10000 | 256 | `481a6452386d69f9b884a3a103eadb847a4bc41233625367f7016556b1ab7a85` |
| `"\uD83D\uDE00"` | S16 | 210000 | 256 | `02261f4e461f6860ad545a3d2921cfcc56b7b460ccd662822201ab80edd283e5` |
| `"\uD800"` | S16 | 10000 | 256 | `1cb3b6d621e2edf4e7cc110a306a16555fb30d091b591af0baa8065ffae974f4` |
| `"\uD800"` | S16 | 210000 | 256 | `c852f45b945f7c167e060781152b9e89b6bf37fa4db2dabe7705f900a8571256` |
| `"a\uD800b"` and `"a\uDC00b"` | S16 | 10000 | 128 | `4396fd3e3421759580a2b3616299e9ca` |
| `"a\uD800b"` and `"a\uDC00b"` | S16 | 10000 | 256 | `4396fd3e3421759580a2b3616299e9caa69d905eeb0cdf5f1ee4053935c09673` |
| `"a\uD800b"` and `"a\uDC00b"` | S16 | 210000 | 256 | `b5e3893b8f877377dc7847c3e691519adb26badf96236b70a94f8f38984ebfae` |
| `"\u0100"` | S16 | 10000 | 256 | `0c3424fcaca9edf8038df81de3cee5e11e9aab5e9d8bd850b5dd01eba61269b5` |
| `"\u20AC"` | S16 | 10000 | 256 | `d37f9f1c66c98821181af76a78aad8af2f3992cc3a466a031d5fbf411230bcf0` |
| `"keystore-p@ss w0rd!"` | S32 | 10000 | 128 | `c52638da97f754748a85b80fd882dd3f` |
| `"keystore-p@ss w0rd!"` | S32 | 10000 | 256 | `c52638da97f754748a85b80fd882dd3f2b26ebf516b5f931ee17c8bae1b11987` |
| `"keystore-p@ss w0rd!"` | S32 | 210000 | 128 | `fb6559c86910a362c290af1a916fc8b7` |
| `"keystore-p@ss w0rd!"` | S32 | 210000 | 256 | `fb6559c86910a362c290af1a916fc8b721dad3f1d84b421f91c5069fa3ad41b3` |
| `"password"` | S16 | 1 | 256 | `4c8e83abe87e8c6797b46b00bc79680111d926586dfb2cfee239d5f2bf9ec2b2` |
| `"password"` | S16 | 2 | 256 | `025510fd864ca97a69d13c3359fe81ecc3e278a85b2937be20a35a936f6a3557` |
| `"password"` | `00` | 1 | 256 | `f34ae8f27c765735d190a9781b8dd6e2ebdd22b5675207999b5664f3a28dd8f5` |

The complete list (every password above with both salts, both iteration
counts and both key lengths, and the other key lengths) is in
`probes/pbkdf2.out.txt`.

### 1.5 Argument errors

| input | where thrown | exception |
|---|---|---|
| empty salt | `PBEKeySpec` constructor | `java.lang.IllegalArgumentException: the salt parameter must not be empty` |
| `null` salt | `PBEKeySpec` constructor | `java.lang.NullPointerException: the salt parameter must be non-null` |
| iterations 0 or negative | `PBEKeySpec` constructor | `java.lang.IllegalArgumentException: invalid iterationCount value` |
| keyBits 0 or negative | `PBEKeySpec` constructor | `java.lang.IllegalArgumentException: invalid keyLength value` |
| `new PBEKeySpec(password)` (no salt) | `generateSecret` | `java.security.spec.InvalidKeySpecException: Salt not found` |
| `new PBEKeySpec(password, salt, iterations)` (no key length) | `generateSecret` | `java.security.spec.InvalidKeySpecException: Key length not found` |

The classes of the constructor exceptions are **Javadoc**; the messages are
**Observed, beyond Javadoc**. None of these have a cause.

## 2. AES/GCM/NoPadding (`gcm.jsh`, `gcm_check.py`)

### 2.1 Output layout

**Javadoc** (`Cipher`): in an AEAD mode "this tag is appended to the
ciphertext during encryption, and is verified on decryption"; all AAD must
be supplied with `updateAAD` before the data.

**Observed:** this is standard AES-GCM (NIST SP 800-38D) with a 96-bit IV
and a 128-bit tag. The encrypted output is

```
ciphertext (exactly as long as the plaintext) || tag (16 bytes)
```

with nothing else: no IV, no salt, no length, no version. The empty
plaintext encrypts to the 16-byte tag alone. Every vector below was
re-computed with the AES-GCM implementation of the Python `cryptography`
package 49.0.0 (`AESGCM(key).encrypt(iv, plaintext, aad)`, which returns
ciphertext followed by tag) and decrypted back with it: `-- 24 values
checked; matching: 24` in `probes/gcm_check.out.txt`.

- Not calling `updateAAD` gives the same output as `updateAAD(new byte[0])`
  (the AAD is then empty).
- Key sizes: 16, 24 and 32 bytes are accepted. Other lengths make `init`
  throw `java.security.InvalidKeyException: Invalid key length (<n>).` with
  `<n>` the key length in bytes (observed for 1, 15, 20 and 33).
  `new SecretKeySpec(new byte[0], "AES")` throws
  `java.lang.IllegalArgumentException: Empty key`.

### 2.2 Test vectors

`K128` = `000102030405060708090a0b0c0d0e0f`,
`K256` = `000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f`,
`IV` = `cafebabefacedbaddecaf888`,
`AAD` = `a1b2c3d4e5f60718293a4b5c6d7e8f90112233445566778899aabbccddeeff00`
(the 32-byte salt `S32` of §1.4),
`SEQ` = `0000000300046bc3a97900010203040506070809fffffffe` (the 24-byte sequence
of `data-streams.md` §5).

| key | AAD | plaintext | output (ciphertext then tag) |
|---|---|---|---|
| K128 | AAD | (empty) | `679a677ce620cc650a836077b3e6e300` |
| K128 | AAD | `00` | `89` `04144d5bead55ad64c8ddfccf46f8252` |
| K128 | AAD | `616263` | `e81ba4` `25a892fedc4cb017fbdd31beb919423b` |
| K128 | AAD | `000102030405060708090a0b0c0d0e0f` | `8978c5b581f28706a219c38351f7aee8` `2b7ff0cbbd5c606a80bb487e8f24996f` |
| K128 | AAD | `000102030405060708090a0b0c0d0e0f10` | `8978c5b581f28706a219c38351f7aee896` `68edcfe3fee8277f0b719a2c2dda2132` |
| K128 | AAD | SEQ | `8979c7b585f3eac20369c9895ff9a4e2800c302da4144f5b` `85d5c186b3955560670bed1c65c68f75` |
| K128 | none / empty | SEQ | `8979c7b585f3eac20369c9895ff9a4e2800c302da4144f5b` `7d98de283ed6bd45944910b8f79dcf58` |
| K128 | first 16 bytes of AAD | SEQ | `8979c7b585f3eac20369c9895ff9a4e2800c302da4144f5b` `46da07edb33fd6c6ea3df199f557215f` |
| K256 | AAD | (empty) | `ccec295eee4043b970618aa38382ded0` |
| K256 | AAD | `00` | `8a` `7ff767f5facd99d7f45756d9598ee7c9` |
| K256 | AAD | `616263` | `ebc1c3` `5fdcd9642ede454888ad61642ba35f2f` |
| K256 | AAD | `000102030405060708090a0b0c0d0e0f` | `8aa2a225ae7f491c4e0257d677108730` `3aad161d5a6daec400dfb2d613f7bfd0` |
| K256 | AAD | `000102030405060708090a0b0c0d0e0f10` | `8aa2a225ae7f491c4e0257d6771087301d` `8b3f7bea08ff85618013b5cb8a6d3a5f` |
| K256 | AAD | SEQ | `8aa3a025aa7e24d8ef725ddc791e8d3a0b27c85820e6958a` `cd618f5143c8b4bd68232ccaf16f0c06` |
| K256 | none / empty | SEQ | `8aa3a025aa7e24d8ef725ddc791e8d3a0b27c85820e6958a` `13645ec4eb7f5d791099d40d806f9fb5` |
| K256 | first 16 bytes of AAD | SEQ | `8aa3a025aa7e24d8ef725ddc791e8d3a0b27c85820e6958a` `1f85a05f32ea87d73aa4711e35d6d57b` |

(The space inside an output separates ciphertext and tag; the bytes are
contiguous.) A 64-byte plaintext vector for each key is in
`probes/gcm.out.txt`.

End to end, PBKDF2 then GCM with the salt as AAD (password
`"keystore-p@ss w0rd!"`, salt = AAD = `S32`, 256-bit key, `IV`, plaintext
`SEQ`):

| iterations | derived key | GCM output |
|---|---|---|
| 10000 | `c52638da97f754748a85b80fd882dd3f2b26ebf516b5f931ee17c8bae1b11987` | `50392700ee927c6c67cf35f5672955a6b3ff01973beb7897` `cad58474986bcfe1ae37e8d2f36a2798` |
| 210000 | `fb6559c86910a362c290af1a916fc8b721dad3f1d84b421f91c5069fa3ad41b3` | `e56688af34e83d2b3f2e6eda6c3a72bb15d08c8fad7324c7` `3cdce7f146c5aeed07e0487bf8df94be` |

### 2.3 Encrypting through `CipherOutputStream`

**Javadoc** (`CipherOutputStream.close()`): close "invokes the `doFinal`
method of the encapsulated `Cipher` object ... The result is written out by
calling the `flush` method of this output stream", then closes the
underlying stream.

**Observed:**

- `DataOutputStream` → `CipherOutputStream` → `ByteArrayOutputStream`,
  written with the `SEQ` calls and then closed, leaves in the sink exactly
  the one-shot `doFinal(SEQ)` output (checked for K128 and K256), and a
  100004-byte payload written in 777-byte pieces equals its one-shot
  encryption as well (100020 bytes).
- The tag is only written by `close()`. After `flush()` but before `close()`
  the sink held 16 of the 40 bytes; how much ciphertext appears before
  `close()` is not specified and should not be relied on. A stream that is
  never closed has no tag.

### 2.4 Decrypting through `CipherInputStream`

**Javadoc** (`CipherInputStream`): the class "may catch
`BadPaddingException` and other exceptions thrown by failed integrity checks
during decryption. These exceptions are not re-thrown, so the client may not
be informed that integrity checks failed."

**Observed, differs:** with AES/GCM an authentication failure **is**
reported, as an `IOException`:

- The exception is thrown by the **first** read call on the stream (here the
  first `readInt()`), for every kind of failure and every size: no plaintext
  byte is delivered before the tag has been verified over the whole input
  (checked with 40-byte and 100040-byte inputs).
- Its class is exactly `java.io.IOException` (not `EOFException`, not a
  `GeneralSecurityException`).
- Its `getMessage()` is the cause's `toString()`, i.e.
  `javax.crypto.AEADBadTagException: ` followed by the cause's message.
- Its `getCause()` is a `javax.crypto.AEADBadTagException` (a subclass of
  `BadPaddingException`, a `GeneralSecurityException`) with no cause of its
  own.
- After the exception a further `read()` on the same stream returns `-1`
  (it looks like a normal end of stream), and `close()` succeeds without an
  exception.

Exact results of reading with `readInt(); readUTF(); readFully(byte[10]);
readInt(); read()` (input is the K256 encryption of `SEQ` unless stated):

| case | first call that throws | exception | cause |
|---|---|---|---|
| correct key | none: `3`, `"k\u00E9y"`, `00010203040506070809`, `-2`, then `read()` = `-1` | | |
| wrong key (one bit flipped) | `readInt` (first) | `java.io.IOException: javax.crypto.AEADBadTagException: Tag mismatch` | `javax.crypto.AEADBadTagException: Tag mismatch` |
| 128-bit key on data encrypted with a 256-bit key | `readInt` (first) | same as above | same |
| last or first tag byte flipped | `readInt` (first) | same | same |
| first ciphertext byte flipped | `readInt` (first) | same | same |
| wrong AAD, or AAD not supplied | `readInt` (first) | same | same |
| wrong IV | `readInt` (first) | same | same |
| last byte removed | `readInt` (first) | same | same |
| correct key, one `00` byte appended | `readInt` (first) | same | same |
| correct key, 16 bytes appended, or the tag appended twice | `readInt` (first) | same | same |
| input of 16 or 17 bytes (prefix of the ciphertext) | `readInt` (first) | same | same |
| input of 0, 1 or 15 bytes | `readInt` (first) | `java.io.IOException: javax.crypto.AEADBadTagException: Input data too short to contain an expected tag length of 16bytes` | `javax.crypto.AEADBadTagException: Input data too short to contain an expected tag length of 16bytes` |
| valid 16-byte encryption of the empty plaintext, correct key | `readInt` (first) | `java.io.EOFException`, message `null`, no cause | |
| valid 16-byte encryption of the empty plaintext, wrong key | `readInt` (first) | `IOException ... Tag mismatch` as above | |
| valid encryption of `00000007` only, correct key | `readUTF` (after `readInt` returned `7`) | `java.io.EOFException`, message `null`, no cause | |
| 100024-byte plaintext, wrong key or last byte flipped | `readInt` (first) | `IOException ... Tag mismatch` as above | |

Notes:

- The too-short message has no space between `16` and `bytes`. It applies
  when the whole input is shorter than 16 bytes, including empty input; an
  input of 16 bytes or more that fails verification always gives
  `Tag mismatch`.
- Appended bytes are not ignored: the last 16 bytes of the input are taken as
  the tag, so any trailing garbage makes verification fail.
- With a correct key and authentic input, running out of plaintext is an
  ordinary `EOFException` (message `null`) from the read that needs more
  bytes, exactly as in `data-streams.md`.

For comparison, one-shot `Cipher.doFinal` on the same inputs throws the
`javax.crypto.AEADBadTagException` itself, unwrapped:
`javax.crypto.AEADBadTagException: Tag mismatch` (wrong key, flipped tag,
appended byte, 16-byte input), and
`javax.crypto.AEADBadTagException: Input data too short to contain an
expected tag length of 16bytes` (0- and 15-byte input).

### 2.5 Other `Cipher` errors observed

These are outside the program shape but were seen while probing:

| action | exception |
|---|---|
| `updateAAD` after `update` of 20 bytes (encryption) | `java.lang.IllegalStateException: Update has been called; no more AAD data` |
| `updateAAD` + `doFinal` again on an encryption `Cipher` after `doFinal`, without a new `init` | `java.lang.IllegalStateException: Must use either different key or  iv for GCM encryption` (two spaces before `iv`) |
| `init` for encryption again with the same key and IV | `java.security.InvalidAlgorithmParameterException: Cannot reuse iv for GCM encryption` |

## 3. Summary of the exact strings

| situation | class | `getMessage()` | cause |
|---|---|---|---|
| GCM tag check fails, read through `CipherInputStream` | `java.io.IOException` | `javax.crypto.AEADBadTagException: Tag mismatch` | `javax.crypto.AEADBadTagException`, `Tag mismatch` |
| GCM input under 16 bytes, read through `CipherInputStream` | `java.io.IOException` | `javax.crypto.AEADBadTagException: Input data too short to contain an expected tag length of 16bytes` | `javax.crypto.AEADBadTagException`, same text without the class prefix |
| authentic but too little plaintext | `java.io.EOFException` | `null` | none |
| GCM tag check fails, one-shot `doFinal` | `javax.crypto.AEADBadTagException` | `Tag mismatch` | none |
| bad AES key length | `java.security.InvalidKeyException` | `Invalid key length (<n>).` | none |
