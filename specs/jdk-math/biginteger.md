# JDK `java.math.BigInteger` as Painless exposes it: behavioural spec

Method: **clean-room, black-box**. No JDK source code was read. That excludes
`src.zip`, the OpenJDK repositories and their mirrors, decompiled or
disassembled classes (no `javap -c`), and anything inside the JDK's
`lib/modules`. Every rule below comes from one of two places:

- the public Java SE 25 API Javadoc on docs.oracle.com, for `BigInteger`,
  `java.lang.Number` and `Comparable`;
- the observed behaviour of the JDK bundled with the Elasticsearch 9.6.0
  distribution, probed with its `jshell`.

Where the two disagree, both are recorded and the observed behaviour wins.
Formulas inferred black-box (e.g. `hashCode`) were checked on fresh random
samples, and the sample counts are given.

The JDK observed (`sources/es-dist/elasticsearch-9.6.0/jdk`). `java -version`:

```
openjdk version "27.0.1.1" 2026-11-17
OpenJDK Runtime Environment (build 27.0.1.1+4-22)
OpenJDK 64-Bit Server VM (build 27.0.1.1+4-22, mixed mode, sharing)
```

Conventions:
- Probe scripts and raw outputs are in `probes/`. `probes/run-all.sh`
  regenerates everything with `jshell --execution local`. Expressions in the
  `.exprs` files use these helpers:
  - `I("x")` = `new BigInteger("x")`;
  - `I("x", r)` = `new BigInteger("x", r)`;
  - `D("x")` = `new BigDecimal("x")`.

  Output lines are `expression<TAB>result`, where:
  - `L` marks a `long`, `(short)` and `(byte)` mark those types, `f` marks a
    float and `d` a double;
  - a byte array prints as hex bytes, `bytes[..]`;
  - an exception prints as `EX <class>: <getMessage()>`.
- "Message" means the exact `getMessage()` text. In an Elasticsearch error
  response it appears as the `reason` of the `caused_by` entry for the script
  exception.
- `MAX` = `Integer.MAX_VALUE` = 2147483647. `MIN` = `Integer.MIN_VALUE`.
- All `int` arithmetic in formulas is 32-bit two's-complement with wrap-around.

---

## 1. What Painless exposes

From `modules/lang-painless/.../java.math.txt` and `java.lang.txt`:

- **Fields:** `ZERO`, `ONE`, `TEN`.
- **Constructors:** `(String)`, `(String, int radix)`.
- **Static methods:** `valueOf(long)`.
- **Instance methods:** `abs`, `add`, `and`, `andNot`, `bitCount`, `bitLength`,
  `byteValueExact`, `clearBit`, `compareTo(BigInteger)`, `divide`,
  `divideAndRemainder`, `flipBit`, `gcd`, `getLowestSetBit`, `intValueExact`,
  `longValueExact`, `max`, `min`, `mod`, `modInverse`, `modPow`, `multiply`,
  `negate`, `not`, `or`, `pow`, `remainder`, `setBit`, `shiftLeft`,
  `shiftRight`, `shortValueExact`, `signum`, `subtract`, `testBit`,
  `toByteArray`, `toString(int)`, `xor`.
- **Inherited:** from `Number`: `byteValue`, `shortValue`, `intValue`,
  `longValue`, `floatValue`, `doubleValue`. From `Object`: `equals`, `hashCode`,
  `toString()`. From `Comparable`: `compareTo(def)`.

Not exposed: the `byte[]` and random constructors, `sqrt`, `isProbablePrime`,
`nextProbablePrime` and `TWO`.

Painless-side note, outside the JDK: Painless resolves methods by name and
arity. `BigInteger.valueOf(x)` therefore always reaches `valueOf(long)`, and
integral arguments widen to `long`.

## 2. Value model and supported range

A `BigInteger` is an arbitrary-precision signed integer. There is no negative
zero.

**Supported range:** |x| < 2^`MAX` (2^2147483647). Any constructor or
operation whose result would fall outside this range throws
`ArithmeticException`, message `BigInteger would overflow supported range`.
The check happens before any large allocation.

| Call | Result |
|---|---|
| `I("2").pow(MAX)` | EX `BigInteger would overflow supported range` |
| `I("2").pow(MAX - 1).bitLength()` | `2147483647` |
| `I("1").shiftLeft(MAX)` | EX overflow |
| `I("1").shiftLeft(MAX - 1).bitLength()` | `2147483647` |
| `I("-1").shiftLeft(MAX - 1).bitLength()` | `2147483646` |
| `I("-1").shiftLeft(MAX)` | EX overflow (the magnitude 2^`MAX` is out of range) |
| `I("3").pow(MAX)`, `I("10").pow(1000000000)` | EX overflow |
| `I("5").setBit(MAX)`, `I("5").flipBit(MAX)` | EX overflow |
| `I("-5").clearBit(MAX)`, `I("-5").flipBit(MAX)` | EX overflow |
| `I("-5").setBit(MAX)` | `-5` (the bit is already set, so the value is unchanged) |
| `I("5").clearBit(MAX)` | `5` |

## 3. Constructors

### 3.1 `BigInteger(String val, int radix)` and `BigInteger(String val)`

`BigInteger(String)` behaves exactly like `BigInteger(String, 10)`. The
input is checked in this order, and the first failure wins:

1. `val == null` → `NullPointerException`, message
   `Cannot invoke "String.length()" because "val" is null`. This comes before
   the radix check: `I(null, 1)` gives this NPE.
2. `radix` outside 2..36 → `NumberFormatException`, message
   `Radix out of range`. This comes before the empty-string check:
   `I("", 1)` and `I("+", 37)` give `Radix out of range`.
3. An optional single leading `-` or `+` is consumed. If nothing remains
   (`""`, `"+"`, `"-"`) → NFE, message `Zero length BigInteger`.
4. If any `-` or `+` remains anywhere in the rest of the string → NFE, message
   `Illegal embedded sign character`. Examples: `"+-1"`, `"--1"`, `"1-"`,
   `"12+3"`, `"0-"`, `"+-"`, and a `-` in the middle of a 40-digit string.
5. Every other character must be a digit in `radix`: `Character.digit(c, radix) >= 0`.
   - This accepts any Unicode decimal digit (Nd), e.g. Arabic-Indic
     `"\u0663\u0664"` → 34, Devanagari, fullwidth `"\uff11\uff12"` → 12.
   - For radix > 10 it also accepts ASCII letters in either case and the
     fullwidth Latin letters: `I("\uff21", 16)` → 10.
   - Superscripts (`²`), Roman numerals (`Ⅳ`), `_`, `,`, `.`, whitespace,
     `U+2212` (minus sign) and the halves of a surrogate pair (e.g. U+1D7CE
     MATHEMATICAL BOLD DIGIT ZERO) are rejected.
   - A rejected character produces an NFE whose message names a fragment of
     the input (§3.2):
     - radix 10: `For input string: "<fragment>"`;
     - any other radix: `For input string: "<fragment>" under radix <radix>`.
6. Leading zeros are allowed: `"000123"` → 123, `"-0"` → 0, `"+0"` → 0.

There is no length limit short of the supported range (§2). A 20000-digit
string parses.

### 3.2 The fragment in `For input string` messages

The message names only the *digit group* that contains the first bad
character, not the whole input. The fragment is found as follows:

1. Remove the sign (step 3 above).
2. Skip leading characters whose digit value is 0. This includes non-ASCII
   zeros such as U+0660.
3. Let L be the length of what remains. Split it, from the left, into a first
   group of `L mod G` characters (or `G` characters if `L mod G == 0`),
   followed by groups of exactly `G` characters.
4. The fragment is the first group, in left-to-right order, that contains a
   character which is not a digit in the radix.

`G(radix)` is the largest k such that radix^k < 2^31:

| radix | 2 | 3 | 4 | 5 | 6–7 | 8 | 9–10 | 11–14 | 15–21 | 22–35 | 36 |
|---|---|---|---|---|---|---|---|---|---|---|---|
| G | 30 | 19 | 15 | 13 | 11 | 10 | 9 | 8 | 7 | 6 | 5 |

This was measured for every radix 2..36 (`probes/bi-parse-groups.out.txt`).

| Input | Message |
|---|---|
| `I(" 1")` | `For input string: " 1"` |
| `I("1.0")`, `I("1e3")` | `For input string: "1.0"`, `"1e3"` |
| `I("0x10")` | `For input string: "x10"` (leading `0` skipped) |
| `I("12345678901234567890x")` | `For input string: "34567890x"` (21 chars: groups of 3, 9, 9) |
| `I("x12345678901234567890")` | `For input string: "x12"` |
| `"1"×13 + "!" + "1"×13` (27 chars) | `For input string: "1111!1111"` |
| `I("\u0660\u0660\u0661!")` | `For input string: "١!"` |
| `I("102", 2)` | `For input string: "102" under radix 2` |
| `I("g", 16)` | `For input string: "g" under radix 16` |
| `"7"×20000 + "!"`, radix 16 | `For input string: "777777!" under radix 16` |

## 4. valueOf, constants, toString

- `valueOf(long)` gives the exact value, from `Long.MIN_VALUE` to
  `Long.MAX_VALUE`.
- `ZERO`, `ONE` and `TEN` are 0, 1 and 10. `valueOf(10) == TEN` is true.
  Values from −16 to 16 come back as the same shared instance
  (`valueOf(16) == valueOf(16)` is true; 17 and −17 are not shared). Identity
  is only observable with Painless `===` and is not part of the contract.
- `toString()` is base 10: an optional `-` and then the digits, with no
  leading zeros. Zero is `"0"`.
- `toString(radix)` uses the digits `0-9a-z`, always lower case, with `-`
  prepended for negative values.
  - If radix is outside 2..36 (0, 1, −16, 37, `MIN`, …), base 10 is used
    silently. The Javadoc says so too.
  - Examples: `255.toString(16)` = `"ff"`, `-255.toString(2)` = `"-11111111"`,
    `-1295.toString(36)` = `"-zz"`, `255.toString(37)` = `"255"`,
    `(2^200 - 1).toString(32)` = 40 `v`s.

## 5. Arithmetic

| Operation | Rule | Errors |
|---|---|---|
| `add`, `subtract`, `multiply` | exact | supported range |
| `negate`, `abs`, `signum` | exact; `signum` ∈ {−1, 0, 1} | — |
| `divide(v)` | quotient truncated toward zero | v = 0 → `ArithmeticException: BigInteger divide by zero` (also 0/0) |
| `remainder(v)` | `this - divide(v)*v`; the sign follows the dividend (or is zero) | v = 0 → `BigInteger divide by zero` |
| `divideAndRemainder(v)` | 2-element array `[divide, remainder]` | v = 0 → `BigInteger divide by zero` |
| `mod(m)` | the result r satisfies 0 ≤ r < m | m ≤ 0 → `ArithmeticException: BigInteger: modulus not positive` (also for 0 mod 0) |
| `gcd(v)` | gcd(\|this\|, \|v\|) ≥ 0; `gcd(0, 0)` = 0 | — |
| `pow(e)` | this^e; `0.pow(0)` = 1 | e < 0 → `ArithmeticException: Negative exponent` (also for 1 and 0); supported range |
| `min(v)`, `max(v)` | the lesser or greater value | — |

### 5.1 Sign tables

| a | b | `divide` | `remainder` | `divideAndRemainder` | `mod` |
|---|---|---|---|---|---|
| 7 | 2 | 3 | 1 | [3, 1] | 1 |
| −7 | 2 | −3 | −1 | [−3, −1] | 1 |
| 7 | −2 | −3 | 1 | [−3, 1] | EX not positive |
| −7 | −2 | 3 | −1 | [3, −1] | EX not positive |
| −1 | 2 | 0 | −1 | [0, −1] | 1 |
| −6 | 3 | −2 | 0 | [−2, 0] | 0 |

Some `mod` and `remainder` results with modulus 3: `-7 mod 3` = 2,
`-6 mod 3` = 0, `7 remainder -3` = 1 and `-7 remainder -3` = −1.

### 5.2 modPow(exponent, m)

This computes this^exponent mod m, with the result in [0, m). The checks run
in this order:

1. m ≤ 0 → `ArithmeticException: BigInteger: modulus not positive`. This comes
   before any invertibility check: `0.modPow(-1, 0)` and `2.modPow(-1, -4)`
   give this message.
2. m = 1 → the result is always 0, even for `0.modPow(0, 1)`,
   `0.modPow(-1, 1)` and `2.modPow(-1, 1)`.
3. exponent = 0 (and m > 1) → 1, including `0.modPow(0, 497)`.
4. exponent < 0 → computes (this^−1 mod m)^|exponent| mod m. If
   gcd(this, m) ≠ 1 the result is
   `ArithmeticException: BigInteger not invertible.` (with the trailing
   period). Examples: `2.modPow(-1, 4)`, `0.modPow(-1, 7)`.
5. A negative base is reduced into [0, m) first: `-4.modPow(13, 497)` = 52,
   and `-5.modPow(-3, 11)` = 8.

Examples: `4.modPow(13, 497)` = 445, `3.modPow(-1, 7)` = 5, `3.modPow(-2, 7)` = 4,
`123456789.modPow(987654321987654321, 1000000007)` = 689051811.

### 5.3 modInverse(m)

The result is x in [0, m) with this·x ≡ 1 (mod m).

1. m ≤ 0 → `BigInteger: modulus not positive`. This is checked first:
   `0.modInverse(0)` gives this message.
2. m = 1 → 0, for any `this`, including 0.
3. gcd(this, m) ≠ 1 → `BigInteger not invertible.` Examples: `2.modInverse(4)`,
   `0.modInverse(7)`, `6.modInverse(10^30)`.

A negative `this` is fine: `-3.modInverse(7)` = 2.

### 5.4 Randomized results

`probes/bi-random.out.txt` holds 1600 random cases (seed 20261228) over all
operations, including the error cases. Each line is
`op<TAB>operands<TAB>=> result`.

## 6. Comparison, equality, hashing

- `compareTo(v)` returns exactly −1, 0 or 1.
- `compareTo(null)` → NPE, message
  `Cannot read field "signum" because "val" is null`.
- Through `Comparable.compareTo(def)` with a non-`BigInteger` → `ClassCastException`,
  e.g. `class java.math.BigDecimal cannot be cast to class java.math.BigInteger (java.math.BigDecimal and java.math.BigInteger are in module java.base of loader 'bootstrap')`.
- `equals(o)` is true only when `o` is a `BigInteger` of equal value.
  `I("3").equals(Integer 3)`, `equals(Long 3)`, `equals(D("3"))` and
  `equals(null)` are all false.
- `min` and `max` on equal values return a value-equal result. Which object
  comes back is unspecified (the Javadoc says either may be returned).

### 6.1 hashCode formula (inferred, verified)

The Javadoc gives no formula. Observed:

```
Write |x| in base 2^32 as digits w[0] (most significant) … w[k-1] (least
significant), k minimal; zero has k = 0.
h = 0
for i in 0 .. k-1:  h = 31*h + w[i]      (32-bit wrap; w[i] is the unsigned 32-bit digit)
hashCode = h * signum(x)                  (32-bit wrap)
```

It was verified on 20000 random `BigInteger`s of up to 300 bits, with
negatives included, and also on the `BigDecimal` cases (`probes/hash.out.txt`).
There were no mismatches.

| x | hashCode |
|---|---|
| 0 | 0 |
| −1 | −1 |
| 4294967295 | −1 |
| 4294967296 | 31 |
| −4294967296 | −31 |
| 2147483648 | −2147483648 |
| 9223372036854775807 | 2147483616 |
| −9223372036854775808 | −2147483648 |
| 18446744073709551616 | 961 |
| 123456789012345678901234567890 | 1915528825 |
| −123456789012345678901234567890 | −1915528825 |

## 7. Bit operations (two's complement, infinite sign extension)

All bit operations act as if the value were stored in two's complement with
infinitely many copies of the sign bit to the left (Javadoc). Results can be
negative.

### 7.1 Logical operations

`and`, `or`, `xor`, `andNot(v)` (= `this & ~v`) and `not()` (= −this − 1).

| a | b | and | or | xor | andNot |
|---|---|---|---|---|---|
| −12 | 12 | 4 | −4 | −8 | −16 |
| −12 | −1 | −12 | −1 | 11 | 0 |
| −12 | 4294967295 | 4294967284 | −1 | −4294967285 | −4294967296 |
| −12 | −4294967296 | −4294967296 | −12 | 4294967284 | 4294967284 |
| −12 | 2^100+12345 | 2^100+12336 | −3 | −(2^100+12339) | −(2^100+12348) |

The full 8×8 table is in `probes/bi-bits.out.txt`.

### 7.2 Shifts

- `shiftLeft(n)` = floor(this · 2^n).
- `shiftRight(n)` = floor(this / 2^n). The rounding is toward −∞, so −5 >> 1 = −3
  and −5 >> 3 = −1.
- A negative n reverses the direction: `shiftLeft(-1)` of −5 = −3, and
  `shiftRight(-1)` of −5 = −10.
- Results:
  - shifting 0 by anything gives 0, including `0.shiftLeft(MAX)` and
    `0.shiftRight(MIN)`;
  - shifting right far enough gives 0 for non-negative values and −1 for
    negative values;
  - `12345.shiftRight(MAX)` = 0 and `-12345.shiftRight(MAX)` = −1.
- `n = MIN`:
  - `x.shiftLeft(MIN)` is a right shift by 2^31: 0 for x ≥ 0 and −1 for x < 0
    (`1.shiftLeft(MIN)` = 0, `-1.shiftLeft(MIN)` = −1);
  - `x.shiftRight(MIN)` for x ≠ 0 is a left shift by 2^31, which throws
    `BigInteger would overflow supported range`.

### 7.3 Single-bit operations

`testBit`, `setBit`, `clearBit` and `flipBit` address bit n of the
two's-complement form.

- n < 0 → `ArithmeticException`, message `Negative bit address`.
- There is no upper limit on n except the supported range:
  - `5.testBit(MAX)` = false and `-5.testBit(MAX)` = true;
  - setting or clearing a bit beyond the range throws only if the value
    changes (§2).
- None of these operations changes the sign.

| x | n | testBit | setBit | clearBit | flipBit |
|---|---|---|---|---|---|
| −5 | 0 | true | −5 | −6 | −6 |
| −5 | 3 | true | −5 | −13 | −13 |
| −5 | 64 | true | −5 | −18446744073709551621 | −18446744073709551621 |
| −256 | 7 | false | −128 | −256 | −128 |
| −256 | 100 | true | −256 | −(2^100+256) | −(2^100+256) |

### 7.4 Counting and byte arrays

| Method | Definition |
|---|---|
| `bitLength()` | number of bits in the minimal two's-complement form, excluding the sign bit; that is, ceil(log2(x < 0 ? −x : x+1)); 0 for 0 and for −1 |
| `bitCount()` | number of bits that differ from the sign bit; for negative x this counts the **zero** bits of x |
| `getLowestSetBit()` | index of the lowest one bit; −1 for 0; for x < 0 the same as for −x |
| `toByteArray()` | big-endian minimal two's complement with at least one sign bit; length = floor(bitLength/8) + 1 |

| x | bitCount | bitLength | lowestSetBit | toByteArray |
|---|---|---|---|---|
| 0 | 0 | 0 | −1 | `00` |
| −1 | 0 | 0 | 0 | `ff` |
| 255 | 8 | 8 | 0 | `00 ff` |
| −256 | 8 | 8 | 8 | `ff 00` |
| −255 | 7 | 8 | 0 | `ff 01` |
| 2147483648 | 1 | 32 | 31 | `00 80 00 00 00` |
| −2147483648 | 31 | 31 | 31 | `80 00 00 00` |
| −9223372036854775808 | 63 | 63 | 63 | `80 00 00 00 00 00 00 00` |
| −2^96 | 96 | 96 | 96 | `ff` + 12×`00` |

## 8. Conversions

### 8.1 Number methods

| Method | Result |
|---|---|
| `intValue()`, `longValue()`, `shortValue()`, `byteValue()` | the low 32/64/16/8 bits of the two's-complement form, so the value wraps |
| `doubleValue()`, `floatValue()` | correctly rounded to nearest, ties to even; ±Infinity when the magnitude rounds past the largest finite value |

- Wrapping examples: `128.byteValue()` = −128, `65535.shortValue()` = −1,
  `(2^64 − 1).longValue()` = −1,
  `123456789012345678901234567890.intValue()` = 1312754386.
- The floating-point conversions were verified on 200000 random values: the
  result always equals `Double.parseDouble(toString())` and
  `Float.parseFloat(toString())` (`probes/conv-check.out.txt`).
- Rounding examples:
  - `9007199254740993` → 9.007199254740992E15 (tie, rounded to even);
  - `9007199254740995` → 9.007199254740996E15;
  - `16777217.floatValue()` → 1.6777216E7;
  - `2^1024 − 2^970 − 1` → 1.7976931348623157E308, but `2^1024 − 2^970` →
    Infinity.
- The doubles print here with `Double.toString`.

### 8.2 Exact narrowing

| Method | Range | Error message (`ArithmeticException`) |
|---|---|---|
| `byteValueExact()` | −128..127 | `BigInteger out of byte range` |
| `shortValueExact()` | −32768..32767 | `BigInteger out of short range` |
| `intValueExact()` | `MIN`..`MAX` | `BigInteger out of int range` |
| `longValueExact()` | `Long.MIN_VALUE`..`Long.MAX_VALUE` | `BigInteger out of long range` |

These messages differ from `BigDecimal`'s, which say `Overflow`.

## 9. NullPointerException messages for null arguments

A null argument produces an NPE whose message is the JVM's "helpful
NullPointerException" text. These texts depend on how the JDK is built
internally; they are listed so that error responses can match verbatim
(`probes/nulls.out.txt`):

| Call | Message |
|---|---|
| `new BigInteger(null)`, `new BigInteger(null, r)` | `Cannot invoke "String.length()" because "val" is null` |
| `add`, `subtract`, `multiply`, `gcd`, `compareTo`, `min`, `max` (null) | `Cannot read field "signum" because "val" is null` |
| `divide`, `remainder`, `divideAndRemainder` (null) | `Cannot read field "mag" because "val" is null` |
| `and`, `or`, `xor`, `andNot` (null) | `Cannot invoke "java.math.BigInteger.intLength()" because "val" is null` |
| `mod(null)`, `modInverse(null)`, `modPow(e, null)` | `Cannot read field "signum" because "m" is null` |
| `modPow(null, m)` | `Cannot read field "signum" because "exponent" is null` |
| `equals(null)` | returns `false` |

The messages were the same for receivers of 0, 1 and 30 digits.

## 10. Javadoc vs observed

No contradictions were found for `BigInteger`. Two points the Javadoc leaves
open are settled by observation:
- `hashCode`: the formula is in §6.1.
- `min`/`max` on equal values may return either value; this cannot be seen
  except through identity.

The supported-range limit is stated in the Javadoc as an implementation
property of the reference implementation. This JDK enforces it exactly as
described in §2.
