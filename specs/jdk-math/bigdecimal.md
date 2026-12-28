# JDK `java.math.BigDecimal` as Painless exposes it: behavioural spec

Method: **clean-room, black-box**. No JDK source code was read. That excludes
`src.zip`, the OpenJDK repositories and their mirrors, decompiled or
disassembled classes (no `javap -c`), and anything inside the JDK's
`lib/modules`. Every rule below comes from one of two places:

- the public Java SE 25 API Javadoc on docs.oracle.com, for `BigDecimal`,
  `MathContext`, `RoundingMode`, `java.lang.Number` and `Comparable`;
- the observed behaviour of the JDK bundled with the Elasticsearch 9.6.0
  distribution, probed with its `jshell`.

Where the two disagree, both are recorded and the observed behaviour wins
(§13). The rules that are not spelled out in the Javadoc were written down as
an independent model and compared with the JDK on random inputs. Each section
gives the sample counts. These rules cover result scales, `divideToIntegralValue`,
`pow` with a context, the string forms, `hashCode` and the conversions.

The JDK observed (`sources/es-dist/elasticsearch-9.6.0/jdk`). `java -version`:

```
openjdk version "27.0.1.1" 2026-11-17
OpenJDK Runtime Environment (build 27.0.1.1+4-22)
OpenJDK 64-Bit Server VM (build 27.0.1.1+4-22, mixed mode, sharing)
```

Companion documents:
- `biginteger.md`;
- `mathcontext-roundingmode.md`, which holds the rounding-mode definitions and
  tables.

Conventions:
- A `BigDecimal` is written `[u, s]`: unscaled value u (an arbitrary integer)
  and scale s (a 32-bit int). Its value is u × 10^−s.
- Results in tables print as `toString() (scale s)`. That form round-trips
  value and scale exactly (§5).
- Probe helpers in `probes/*.exprs`:
  - `D("x")` = `new BigDecimal("x")`;
  - `I("x")` = `new BigInteger("x")`;
  - `mc(p)` = `new MathContext(p)` (`HALF_UP`);
  - `mc(p, M)` = `new MathContext(p, RoundingMode.M)`.

  Output lines are `expression<TAB>result`. An exception prints as
  `EX <class>: <getMessage()>`.
- "Message" means the exact `getMessage()` text. It becomes the `reason` of
  the `caused_by` entry in an Elasticsearch script error.
- Term definitions:
  - *precision(u)* is the number of decimal digits of |u|; precision(0) = 1.
  - *stripped form* of a nonzero value: the representation `[u*, s*]` whose
    u* has no trailing decimal zero.
  - *ps*: the preferred scale of an operation (§6).
  - `MAX` = 2147483647 and `MIN` = −2147483648.

---

## 1. What Painless exposes

From `modules/lang-painless/.../java.math.txt` and `java.lang.txt`:

- **Fields:** `ZERO`, `ONE`, `TEN`. These are `[0,0]`, `[1,0]` and `[10,0]`.
- **Constructors:** `(String)`, `(String, MathContext)`.
- **Static methods:** `valueOf(double)`.
- **Instance methods:**
  - `abs()`, `abs(MathContext)`, `add` (with and without a context);
  - `byteValueExact`, `compareTo(BigDecimal)`;
  - `divide`, `divideAndRemainder`, `divideToIntegralValue` (each with and
    without a context);
  - `intValueExact`, `longValueExact`, `max`, `min`;
  - `movePointLeft`, `movePointRight`, `multiply` (with and without a context);
  - `negate`, `plus` (each with and without a context);
  - `pow(int)`, `pow(int, MathContext)`, `precision`, `remainder` (with and
    without a context);
  - `round`, `scale`, `scaleByPowerOfTen`, `setScale(int)`,
    `setScale(int, RoundingMode)`, `shortValueExact`, `signum`;
  - `stripTrailingZeros`, `subtract` (with and without a context);
  - `toBigInteger`, `toBigIntegerExact`, `toEngineeringString`,
    `toPlainString`, `ulp`.
- **Inherited:** from `Number`: `byteValue`, `shortValue`, `intValue`,
  `longValue`, `floatValue`, `doubleValue`. From `Object`: `equals`, `hashCode`,
  `toString`. From `Comparable`: `compareTo(def)`.

Not exposed, so not specified:
- the `double`, `BigInteger`, `int`, `long` and `char[]` constructors;
- `valueOf(long)` and `valueOf(long, int)`;
- `unscaledValue`, `sqrt`, `TWO`;
- the legacy `ROUND_*` methods;
- `divide(BigDecimal, RoundingMode)` and `divide(BigDecimal, int, RoundingMode)`.

## 2. Value model

- The scale is any int from `MIN` to `MAX`. The unscaled value is limited only
  by `BigInteger`'s supported range (`biginteger.md` §2).
- There is no NaN, no infinity and no negative zero: `D("-0.00")` is `[0, 2]`.
- `precision()` = precision(u). For zero it is 1 (`D("0E+9").precision()` = 1).
  `scale()` = s. `signum()` ∈ {−1, 0, 1}.
- The same number can have many representations, a *cohort*: `[20,1]` (2.0)
  and `[200,2]` (2.00). `equals` distinguishes them; `compareTo` does not (§8).

## 3. The String constructors

### 3.1 Grammar and resulting scale

The Javadoc grammar is accurate:

```
[sign] significand [exponent]
sign        = '+' | '-'                       (ASCII only, at most one)
significand = digits '.' [digits] | '.' digits | digits
exponent    = ('e' | 'E') [sign] digits       (ASCII 'e'/'E' only)
digit       = any char with Character.isDigit(c), mapped by Character.digit(c, 10)
```

- The scale is the number of fraction digits minus the exponent. It must fit
  in an int.
- Leading zeros are kept in the count of fraction digits only:
  `"0001.2300"` → `[12300, 4]`.
- The exponent's leading zeros are free: `"1E00000000000000000000000000003"` →
  `1E+3`.
- Digits from any Nd block are accepted, in the significand and in the
  exponent:
  - `"\u0663.\u0661\u0664"` → `3.14`;
  - `"\uff11\uff12E\uff13"` → `1.2E+4`;
  - `"1E\u0663"` → `1E+3`;
  - Devanagari digits work too.
- The following are rejected:
  - a fullwidth `Ｅ`;
  - `U+2212` (minus sign);
  - a supplementary digit such as U+1D7CE, because each of its surrogate
    halves is examined separately.

| Input | Result |
|---|---|
| `"0"`, `"-0"`, `"+0"` | `0 (scale 0)` |
| `"0.00"`, `"-0.00"` | `0.00 (scale 2)` |
| `"1.23E3"`, `"1.23e+3"` | `1.23E+3 (scale -1)` |
| `"12.3E+7"` | `1.23E+8 (scale -6)` |
| `"-1.23E-12"` | `-1.23E-12 (scale 14)` |
| `"1234.5E-4"` | `0.12345 (scale 5)` |
| `"0E+7"`, `"0E-7"`, `"-0E-7"` | `0E+7 (scale -7)`, `0E-7 (scale 7)`, `0E-7 (scale 7)` |
| `".5"`, `"-.5"`, `"+.5"` | `0.5`, `-0.5`, `0.5` (scale 1) |
| `"5."`, `"5.E3"` | `5 (scale 0)`, `5E+3 (scale -3)` |
| `"1E2147483647"` | `1E+2147483647 (scale -2147483647)` |
| `"1E2147483648"` | `1E+2147483648 (scale -2147483648)`, accepted because the scale is `MIN` |
| `"10E2147483647"` | `1.0E+2147483648 (scale -2147483647)` |
| `"1E-2147483647"` | `1E-2147483647 (scale 2147483647)` |
| `"1E-2147483648"`, `"0.1E-2147483647"`, `"0E-2147483648"` | NFE `Exponent overflow.` (scale `MAX`+1) |

### 3.2 Errors: classes, messages, order

All errors are `NumberFormatException`, except a null input (NPE, §12). The
input is scanned left to right. The first problem found decides the message.
After the scan come two more checks: "no digits", then "scale out of range".

The message for a stray character depends on the input's length. Let n be the
length of the string after removing one leading `+` or `-`, if present.
Strings with n ≤ 18 and strings with n > 18 report a stray character in the
significand differently. Every other message is the same for both lengths
(`probes/bd-parse-len.out.txt`). The probe combined 9 prefixes (none, a sign,
`0.`, `.`, `-0.`, `00000`, `1.`, `-1.`) with 8 kinds of trailing junk, for
total lengths 15 to 28.

| Problem (first one found, scanning left to right) | Message when n ≤ 18 | Message when n > 18 |
|---|---|---|
| a character in the significand that is not a digit, the first `.`, or `e`/`E`. This includes a second sign, a misplaced sign, a space, `_`, `,`, `x`, `N` of `NaN` and `I` of `Infinity` | ``Character <c> is neither a decimal digit number, decimal point, nor "e" notation exponential mark.`` where `<c>` is the offending UTF-16 unit | `Character array is missing "e" notation exponential mark.` |
| a second `.` in the significand | `Character array contains more than one decimal point.` | same |
| in the exponent, a character that is not a digit, after `e`/`E` and an optional single sign: `"1E+-3"`, `"1EE3"`, `"1E3.5"`, `"1E3a"`, `"1E3E4"` | `Not a digit.` | same |
| in the exponent, more than 10 digits after skipping leading zeros: `"1E99999999999"`, `"E11111111111"` | `Too many nonzero exponent digits.` | same |
| an exponent marker with no digits after it: `"1E"`, `"1E+"`, `"1E-"` | message is `null` | `null` |
| the empty string `""` | message is `null` | — |
| no significand digits at all: `"+"`, `"-"`, `"."`, `"+."`, `"E5"`, `".E5"`, `"E"+zeros+"5"` | `No digits found.` | same |
| resulting scale outside the int range: `"1E9999999999"`, `"1E-2147483648"` | `Exponent overflow.` | same |

Examples of the length rule:
- `"1"×17 + "x"` (n = 18) → ``Character x is neither …``;
- `"1"×18 + "x"` (n = 19) → `Character array is missing "e" notation exponential mark.`;
- `"-" + "1"×17 + "x"` (n = 18) → ``Character x …``;
- `"00000" + "1"×14 + "x"` (n = 20) → `missing "e"`.

Examples of the scanning order:
- `"1.2.x"` → `more than one decimal point`;
- `"1x.2.3"` → ``Character x …``;
- `"1.2.3E99999999999"` → `more than one decimal point`;
- `"1E99999999999.1.1"` → `Too many nonzero exponent digits.`;
- `"E" + "1"×20` → `Too many nonzero exponent digits.` This exponent check
  runs during the scan, before `No digits found.`

### 3.3 `BigDecimal(String, MathContext)`

1. The string is parsed as in §3.1–3.2, so parse errors come first:
   `new BigDecimal("1x", null)` → NFE.
2. A null context is then an NPE (§12).
3. The value is then rounded like `round(mc)` (§7.10), with ps = the parsed
   scale.
   - `"123.456"`, mc(4) → `123.5`; mc(2) → `1.2E+2 (scale -1)`;
     mc(0) → `123.456`.
   - `"999.99"`, mc(3) → `1.00E+3 (scale -1)`.
   - `"0.000"`, mc(1) → `0.000`.
   - `"1.25"`, mc(2, UNNECESSARY) → `ArithmeticException: Rounding necessary`.
4. The int-range check applies to the **rounded** scale:
   - `"15E-2147483648"`, mc(1) → `2E-2147483647 (scale 2147483647)` is
     accepted, although the unrounded scale would overflow;
   - `"99E+2147483647"`, mc(1) and `"999E+2147483646"`, mc(1) → NFE
     `Exponent overflow.`, because rounding pushes the scale below `MIN`.

## 4. valueOf(double)

`BigDecimal.valueOf(d)` equals `new BigDecimal(Double.toString(d))`, in value
**and** scale. This was verified on 200000 random doubles
(`probes/valueof-check.out.txt`). `NaN` and `±Infinity` → NFE
`Infinite or NaN`.

| d | Result |
|---|---|
| 0.1 | `0.1 (scale 1)` |
| 0.0, −0.0 | `0.0 (scale 1)` (there is no negative zero) |
| 1.0, 100.0 | `1.0 (scale 1)`, `100.0 (scale 1)` |
| 1e-3, 1e-4 | `0.001 (scale 3)`, `0.00010 (scale 5)` (from `"1.0E-4"`) |
| 1e6, 1e7 | `1000000.0 (scale 1)`, `1.0E+7 (scale -6)` |
| 1e22 | `1.0E+22 (scale -21)` |
| `Double.MIN_VALUE` | `4.9E-324 (scale 325)` |
| `Double.MAX_VALUE` | `1.7976931348623157E+308 (scale -292)` |
| 9007199254740993.0 | `9007199254740992 (scale 0)` (the double is already rounded) |
| (double) 0.1f | `0.10000000149011612 (scale 17)` |

An implementation needs Java's exact `Double.toString` algorithm (shortest
repr). That algorithm is outside this spec.

Painless-side note, outside the JDK: `valueOf(double)` is the only `valueOf`
whitelisted, and Painless resolves by name and arity. `BigDecimal.valueOf(1)`
in Painless therefore passes `1.0` and yields `1.0 (scale 1)`. A long above
2^53 loses precision before it reaches the JDK.

## 5. String forms

The three methods below follow these rules exactly. A model was compared with
the JDK on 300000 random `[u, s]`, including zeros and scales near `MIN` and
`MAX`, with no mismatch (`probes/string-check.out.txt`).

Let c = the decimal digits of |u| (`"0"` for zero), L = length of c, and
adj = −s + (L − 1), the adjusted exponent, computed without overflow. A `-`
prefix is added when u < 0; zero is never signed.

### 5.1 toString()

- If s ≥ 0 and adj ≥ −6, plain notation is used:
  - s = 0 → c;
  - L > s → c with a `.` inserted s digits from the right;
  - otherwise `0.` + (s − L) zeros + c.
- Otherwise scientific notation is used: the first digit of c, then `.` and
  the rest if L > 1, then `E`, then `+` for adj ≥ 0 or `-` for adj < 0, then
  |adj|.
- The output round-trips through `new BigDecimal(String)` to the same `[u, s]`.

### 5.2 toEngineeringString()

The plain case is the same as for `toString`. In the exponent case:

- **u ≠ 0:** let k = adj mod 3, the non-negative residue. The integer part
  takes k+1 digits of c, padded on the right with zeros if L < k+1. A `.` and
  the remaining digits follow if L > k+1. The exponent is E = adj − k, written
  as `E+E` or `E-|E|`. **If E = 0 the exponent is omitted.**
- **u = 0:** with k = adj mod 3:
  - k = 0 → `0E±adj`;
  - k = 1 → `0.00E±(adj+2)`;
  - k = 2 → `0.0E±(adj+1)`.

  This keeps the scale: parsing the output gives the original scale back.

### 5.3 toPlainString()

- s ≤ 0: c followed by −s zeros. For zero it is just `"0"`, whatever the
  scale.
- s > 0: as in the plain case of `toString`.
- A result too long for a Java String throws
  `java.lang.OutOfMemoryError: too large to fit in a String`. Examples:
  `[1, -2147483647]`, `[1, 2147483647]`, `[0, 2147483647]`.
- Somewhat shorter results can run out of heap:
  `java.lang.OutOfMemoryError: Java heap space`, depending on `-Xmx`.
  `[1, -1100000000]` failed with a 2 GB heap and succeeded with a 3 GB heap.

### 5.4 Examples

| [u, s] | toString | toPlainString | toEngineeringString |
|---|---|---|---|
| [123, −10] | `1.23E+12` | `1230000000000` | `1.23E+12` |
| [123, −6] | `1.23E+8` | `123000000` | `123E+6` |
| [123, −5] | `1.23E+7` | `12300000` | `12.3E+6` |
| [123, −1] | `1.23E+3` | `1230` | `1.23E+3` |
| [123, 8] | `0.00000123` | `0.00000123` | `0.00000123` |
| [123, 9] | `1.23E-7` | `0.000000123` | `123E-9` |
| [123, 10] | `1.23E-8` | `0.0000000123` | `12.3E-9` |
| [−10, −1] | `-1.0E+2` | `-100` | `-100` (E = 0, no exponent) |
| [−10, −4] | `-1.0E+5` | `-100000` | `-100E+3` (zero-padded) |
| [−10, 8] | `-1.0E-7` | `-0.00000010` | `-100E-9` |
| [0, −1] | `0E+1` | `0` | `0.00E+3` |
| [0, −2] | `0E+2` | `0` | `0.0E+3` |
| [0, −3] | `0E+3` | `0` | `0E+3` |
| [0, 6] | `0.000000` | `0.000000` | `0.000000` |
| [0, 7] | `0E-7` | `0.0000000` | `0.0E-6` |
| [0, 8] | `0E-8` | `0.00000000` | `0.00E-6` |
| [0, `MIN`] | `0E+2147483648` | `0` | `0.0E+2147483649` |
| [123, `MIN`] | `1.23E+2147483650` | (OOM) | `12.3E+2147483649` |
| [123, `MAX`] | `1.23E-2147483645` | (OOM) | `12.3E-2147483646` |

There are 240 more grid rows in `probes/bd-tostring.out.txt`.

## 6. The scale and rounding framework

Every arithmetic operation has an exact mathematical result v and a
**preferred scale** ps. The rules below determine the scale of the returned
representation, R1 for contexts and R0 for exact operations. They were checked
on 60000 random cases for each of 16 operations: add, subtract and multiply
with and without a context, divide with and without a context, round,
negate(mc), divideToIntegralValue with and without a context, remainder with
and without a context, divideAndRemainder(mc) and setScale. All cases agreed,
exception messages included (`probes/model-check.out.txt`).

Preferred scales (from the Javadoc table, confirmed):

| Operation | ps |
|---|---|
| `add`, `subtract` | max(this.scale, other.scale) |
| `multiply` | this.scale + other.scale |
| `divide`, `divideToIntegralValue` | this.scale − divisor.scale |
| `round`, `plus(mc)`, `negate(mc)`, `abs(mc)`, `new BigDecimal(String, mc)` | this.scale (or the parsed scale) |
| `pow(n)` | this.scale × n |

**R0, an exact operation (no context, or precision 0):** the result is v at
scale max(ps, s*), where s* is the scale of v's stripped form. For zero v the
scale is ps.
- For `add`, `subtract`, `multiply` and `pow`, the exact result is always
  representable at ps, so the scale is exactly ps.
- For `divide`, the scale is the larger of ps and the smallest scale that
  represents the quotient exactly (§7.3).

**R1, an operation with `MathContext` precision p > 0 and rounding mode m:**
1. **v = 0:** the result is zero at scale ps. Precision does not reduce it:
   `1.234 − 1.23400` with mc(2) → `0.00000 (scale 5)`.
2. **v ≠ 0** with stripped form `[u*, s*]` and d = precision(u*):
   - **d ≤ p, so v fits:** the result is v at the scale closest to ps among the
     exact representations with at most p digits. That scale is
     clamp(ps, s*, s* + (p − d)).
   - **d > p, so v does not fit:** v is rounded to p significant digits by
     mode m (`mathcontext-roundingmode.md` §4). The result has **exactly p
     digits**, so trailing zeros are kept, and its scale is s* − (d − p). If
     the rounding carries into a (p+1)-th digit, as `999.5` → `1000` does, the
     result becomes 10^(p−1) with the scale reduced by one more, i.e. still p
     digits. With m = `UNNECESSARY` and a nonzero discarded part, the
     operation throws `ArithmeticException: Rounding necessary`.
3. For a non-terminating quotient d is infinite. Rule 2's "does not fit"
   branch applies.

Worked examples:
- `1000 + 0.00`, mc(10): v = 1000, s* = −3, d = 1, ps = 2, so the scale is
  clamp(2, −3, 6) = 2 → `1000.00`.
- `1000 + 0.00`, mc(2): the scale is clamp(2, −3, −2) = −2 → `1.0E+3`.
- `21/110`, mc(3, FLOOR) → `0.190 (scale 3)`. The result is inexact, so it
  keeps 3 digits.
- `19/100`, mc(3, FLOOR) → `0.19 (scale 2)`. The result is exact: s* = 2,
  ps = 0, and the scale is clamp(0, 2, 3) = 2.
- `round(120, mc(2))` → `1.2E+2 (scale -1)` in every mode, `UNNECESSARY`
  included. The value fits in 2 digits only at scale −1.

## 7. Operations

### 7.1 add, subtract

- **Exact:** the scale is max of the two scales.
  - `1.5 + 2.25` = `3.75`;
  - `1.50 + -1.5` = `0.00`;
  - `1E+3 + 1` = `1001`;
  - `1E+3 + 1E+2` = `1.1E+3 (scale -2)`;
  - `0E+3 + 0E+5` = `0E+3`.
- **With a context:** R1 with ps = max scale.

| Expression | Result |
|---|---|
| `1.5 + 2.25`, mc(2) | `3.8 (scale 1)` |
| `1E+3 + 1`, mc(2) / mc(4) | `1.0E+3 (scale -2)` / `1001` |
| `0E-5 + 1.234`, mc(10) | `1.23400 (scale 5)` |
| `0E+5 + 1.234`, mc(2) | `1.2 (scale 1)` |
| `0.00 + 1E+3`, mc(10) | `1000.00 (scale 2)` |
| `0E-5 + 0E+5`, mc(10) | `0.00000 (scale 5)` |
| `1 + 1E-20`, mc(5) / mc(5, UP) / mc(5, UNNECESSARY) | `1.0000` / `1.0001` / EX `Rounding necessary` |
| `1 − 1E-20`, mc(5, FLOOR) / mc(5) | `0.99999 (scale 5)` / `1.0000 (scale 4)` |
| `1 + 1E-2147483647`, mc(5, UP) | `1.0001` (a far-away operand acts as a sticky digit, with no huge intermediate) |
| `0 − (−5.678)`, mc(2) | `5.7` |
| `0.000 − 5`, mc(3) | `-5.00 (scale 2)` |

These rows differ from the Javadoc wording on zero operands (§13).

### 7.2 multiply

- **Exact:** the result is `[u1·u2, s1+s2]`.
  - `1.5 × 2.25` = `3.375`;
  - `-1.50 × 0.0` = `0.000`;
  - `1E+3 × 1E-5` = `0.01`.
- **With a context:** R1 with ps = s1 + s2.
  - `1.5 × 1.5`, mc(2) → `2.3`;
  - mc(2, HALF_EVEN) → `2.2`;
  - mc(2, UNNECESSARY) → EX `Rounding necessary`.

### 7.3 divide(BigDecimal), exact

Checks and results, in order:
1. divisor = 0: `0/0` → `ArithmeticException: Division undefined`. A nonzero
   value divided by 0 → `ArithmeticException: Division by zero`. Any zero
   divisor counts, e.g. `0E+5`.
2. dividend = 0 → zero at ps, e.g. `0.00 / 7.000` = `0E+1 (scale -1)`.
3. If the quotient has a terminating decimal expansion, it is returned at
   scale max(ps, s*).
4. Otherwise → `ArithmeticException: Non-terminating decimal expansion; no exact representable decimal result.`

| Expression | Result |
|---|---|
| `6 / 2`, `6.0 / 2`, `6 / 2.0`, `6.00 / 2.0` | `3`, `3.0`, `3`, `3.0` |
| `1 / 8`, `1 / 32`, `1 / 1024` | `0.125`, `0.03125`, `0.0009765625` |
| `100 / 4`, `1E+3 / 8`, `1E+3 / 1E+1` | `25`, `125`, `1E+2 (scale -2)` |
| `12 / 0.0016` | `7.5E+3 (scale -2)` (ps = −4, needs −2) |
| `1 / 5E-10` | `2E+9 (scale -9)` |
| `1 / 3`, `1.00 / 3`, `2 / 6` | EX non-terminating |

### 7.4 divide(BigDecimal, MathContext)

1. The zero-divisor checks come first: `Division undefined` and
   `Division by zero`, even with `UNNECESSARY`.
2. p = 0 behaves exactly like §7.3.
3. p > 0: a zero dividend gives zero at ps. A terminating quotient follows R1.
   A non-terminating quotient is rounded to p digits.

| Expression | Result |
|---|---|
| `2/3`, mc(5) / mc(5, DOWN) / mc(5, UNNECESSARY) | `0.66667` / `0.66666` / EX `Rounding necessary` |
| `6.00/2`, mc(5) / mc(2) / mc(1) | `3.00` / `3.0` / `3` |
| `600/2.00`, mc(5) | `3E+2 (scale -2)` |
| `1/8`, mc(2) / mc(3) / mc(10) | `0.13` / `0.125` / `0.125` |
| `1/3`, DECIMAL32 / DECIMAL64 / DECIMAL128 | `0.3333333` / `0.3333333333333333` / 34 threes |
| `2/3`, DECIMAL128 | `0.6666666666666666666666666666666667` |
| `1E+10/3`, mc(3) | `3.33E+9 (scale -7)` |
| `0E+5/3.0`, mc(3) | `0E+6 (scale -6)` |
| `995/1`, mc(2) / `994/1`, mc(2) | `1.0E+3` / `9.9E+2` |
| `1/3`, UNLIMITED | EX non-terminating |

The behaviour near the scale limits is quirky (§10.3).

### 7.5 divideToIntegralValue(divisor) and divideToIntegralValue(divisor, mc)

Let q be the integer part of this/divisor, truncated toward zero. Checks:
- the zero-divisor checks first (`Division undefined` / `Division by zero`);
- then, with p > 0 and q ≠ 0: if precision(q) > p →
  `ArithmeticException: Division impossible`.

Result:
- q = 0 → zero at ps;
- otherwise q at the scale closest to ps that represents q exactly, with at
  most p digits when p > 0. That scale is clamp(ps, s*, s* + p − d), or
  max(ps, s*) without a context or with p = 0. Here `[u*, s*]` is q stripped,
  so s* ≤ 0, and d = precision(u*).

The rounding mode never matters. Even `UNNECESSARY` does not throw.

| Expression | Result |
|---|---|
| `7.5 / 2`, `7.50 / 2` | `3.0`, `3.00` |
| `7.5 / 0.2`, `7.5 / 0.20`, `75 / 0.20` | `37`, `37`, `375` |
| `1E+3 / 10`, `1E+3 / 3` | `1E+2 (scale -2)`, `333` |
| `1E+3 / 1E+4`, `100 / 1E+1` | `0.0 (scale 1)`, `10.0 (scale 1)` |
| `-0.5 / 2`, `0 / 2.0` | `0.0`, `0E+1 (scale -1)` |
| `70 / 2`, mc(1) / mc(2) | EX `Division impossible` / `35` |
| `700 / 2`, mc(2) / mc(3) | `3.5E+2 (scale -1)` / `350` |
| `7.50 / 2`, mc(1) / mc(5) | `3` / `3.00` |
| `1E+3 / 1`, mc(1) | `1E+3 (scale -3)` |

### 7.6 remainder(divisor) and remainder(divisor, mc)

The remainder is `this − q × divisor`, computed exactly. Here q is the result
of `divideToIntegralValue` (with the same context), **including q's scale**.
The result's scale is therefore max(this.scale, q.scale + divisor.scale). The
sign follows the dividend; this is not a modulo. The errors are those of §7.5.

| Expression | Result |
|---|---|
| `7 % 2`, `-7 % 2`, `7 % -2`, `-7 % -2` | `1`, `-1`, `1`, `-1` |
| `7.5 % 0.2`, `7.5 % 0.20`, `7.50 % 0.2` | `0.1`, `0.10`, `0.10` |
| `1E+3 % 7E+1` | `2E+1 (scale -1)` |
| `1E+3 % 1E+4` | `1E+3 (scale -3)` |
| `6 % 2`, `6 % 2.0`, `6.00 % 2` | `0`, `0.0`, `0.00` |
| `0 % 2.0` | `0 (scale 0)` (q = `0E+1`, and `0E+1 × 2.0` has scale 0) |
| `70 % 3`, mc(1) | EX `Division impossible` |

### 7.7 divideAndRemainder

The result is `[divideToIntegralValue(...), remainder(...)]` with the same
context, so §7.5–7.6 apply to each element.
- `-7.5 ÷ 2` → `[-3.0, -1.5]`;
- `7.5 ÷ 0.20` → `[37, 0.10]`;
- `0.000 ÷ 7` → `[0.000, 0.000]`;
- `700 ÷ 3` with mc(2) → EX `Division impossible`.

### 7.8 pow(int n)

- Checks: n < 0 or n > 999999999 → `ArithmeticException: Invalid operation`.
  This applies to zero bases too.
- n = 0 → `ONE` `[1, 0]`, even for `0.00`.
- Otherwise the result is `[u^n, s·n]`, exact.
  - `1.5^2` = `2.25`;
  - `0.00^3` = `0.000000`;
  - `-1.1^3` = `-1.331`;
  - `1E+2^3` = `1E+6 (scale -6)`.
- A scale s·n outside the int range throws:
  - `Underflow` when it is above `MAX`, e.g. `1E-1000000 ^ 3000`;
  - `Overflow` when it is below `MIN`, e.g. `1E+1000 ^ 3000000`.

  A zero base instead saturates the scale (§10.2). The scale check comes
  before the size of u^n matters.
- If u^n is out of `BigInteger` range → `BigInteger would overflow supported range`,
  e.g. `1.0 ^ 999999999` and `10 ^ 999999999`. `1 ^ 999999999` = `1`.

### 7.9 pow(int n, MathContext mc)

The checks run in this order:
1. |n| > 999999999 → `Invalid operation`.
2. p = 0 and n < 0 → `Invalid operation`.
3. p > 0 and the number of decimal digits of |n| > p → `Invalid operation`.
   For example 123456 with mc(5) fails, while 12345 with mc(5) passes.

After the checks:
- n = 0 → `ONE`.
- p = 0 → same as `pow(n)`.
- p > 0: this follows the ANSI X3.274-1996 procedure that the Javadoc
  describes, confirmed in detail black-box (4000 random cases, all matching,
  `probes/bd-pow-mc.out.txt`):
  1. Let `elength` = the number of decimal digits of |n|. The working context
     has `p + elength + 1` digits and the same rounding mode. If that sum
     exceeds `MAX` → `IllegalArgumentException: Digits < 0`.
  2. Start with acc = 1 and walk the bits of |n| from the most significant
     1-bit down to bit 0. Before each bit except the first, set
     acc = acc × acc (working context). When the bit is 1, set
     acc = acc × this (working context). Each step is a `multiply(…, mc)`
     with R1 semantics.
  3. If n < 0, set acc = 1 ÷ acc in the working context; this is
     `divide(…, mc)`. A zero base therefore gives `Division by zero`.
  4. The result is acc rounded to mc, i.e. `round(mc)`.
- Consequence: the result is **not always correctly rounded**. 12 of the
  random cases with 0 ≤ n ≤ 300 differ from `pow(n).round(mc)`:
  - `-2545.4262 ^ 7`, mc(1, UP) → `-8E+23`, where exact-then-round gives
    `-7E+23`;
  - `-38396.08952 ^ 5`, mc(2, HALF_UP) → `-8.4E+22` (exact: `-8.3E+22`).
- With `UNNECESSARY`, an inexact intermediate or final rounding throws
  `Rounding necessary`: `1.1^2`, mc(2, UNNECESSARY) → EX, and mc(3,
  UNNECESSARY) → `1.21`.
- More examples:
  - `2^10`: mc(2) → `1.0E+3`, mc(4) → `1024`;
  - `2.00^10`, mc(10) → `1024.000000 (scale 6)`;
  - `2^-1`, mc(5) → `0.5`;
  - `1.5^-1`, mc(5) → `0.66667`;
  - `3^40`: DECIMAL32 → `1.215767E+19`, DECIMAL64 → `1.215766545905693E+19`.

### 7.10 round, plus, negate, abs

- `round(mc)` and `plus(mc)` are identical: R1 with ps = this.scale. With
  p = 0 the value is returned unchanged.
- `negate(mc)` and `abs(mc)` are R1 applied to −this and |this|.
- `plus()`, `negate()` and `abs()` are exact and keep the scale:
  `negate(0.00)` = `0.00`.
- Zero keeps its scale under every context: `0.000.plus(mc(2))` = `0.000`,
  and `0E+5.plus(mc(2))` = `0E+5`. This contradicts the Javadoc of `plus(mc)`
  (§13).

| Expression | Result |
|---|---|
| `123.455.round(mc(5))` / HALF_EVEN / HALF_DOWN | `123.46` / `123.46` / `123.45` |
| `123.465.round(mc(5, HALF_EVEN))` | `123.46` |
| `123.455.round(mc(7))` | `123.455` (ps = 3 is kept) |
| `123.455.round(mc(1))`, `987.455.round(mc(1))` | `1E+2`, `1E+3` |
| `99.99.round(mc(2))` / DOWN | `1.0E+2` / `99` |
| `-99.99.round(mc(2, FLOOR))` | `-1.0E+2` |
| `0.000123455.round(mc(3))` | `0.000123` |

### 7.11 setScale(newScale, mode) and setScale(newScale)

- `setScale(newScale)` is `setScale(newScale, UNNECESSARY)`.
- newScale ≥ scale: exact, with zeros appended. `1.5 → setScale(3)` gives
  `1.500`.
- newScale < scale: u is divided by 10^(scale − newScale) and rounded by mode.
  - `UNNECESSARY` with a nonzero remainder → `Rounding necessary`.
  - Negative scales work: `12345 → setScale(-3, HALF_UP)` gives `1.2E+4`,
    `12345 → setScale(-6, UP)` gives `1E+6`, `0 → setScale(-6, UNNECESSARY)`
    gives `0E+6`.
- A zero value accepts any newScale.
- At the extremes, for a nonzero value:
  - scale − newScale > `MAX`, e.g. `1 → setScale(MIN, any)` →
    `ArithmeticException: Underflow`. This check comes before the rounding
    check.
  - Large but in-range differences need 10^difference. If that is out of
    `BigInteger` range → `BigInteger would overflow supported range`, even
    when the rounded result would be zero: `1 → setScale(MIN+1, DOWN)`.
    `1 → setScale(-1000000, DOWN)` = `0E+1000000` works.
  - `1 → setScale(MAX)` → `BigInteger would overflow supported range`.

### 7.12 stripTrailingZeros

- A zero value returns `BigDecimal.ZERO` `[0, 0]`. It is the same instance.
- Otherwise the result is the stripped form: `600.0` → `6E+2 (scale -2)`,
  `100` → `1E+2`, `1.2300` → `1.23`.
- If stripping would push the scale below `MIN` →
  `ArithmeticException: Overflow`: `100E+2147483647`, `10E+2147483648`.

### 7.13 movePointLeft(n) and movePointRight(n)

- `movePointLeft(n)` = this × 10^−n, with scale max(scale + n, 0).
- `movePointRight(n)` = this × 10^n, with scale max(scale − n, 0).
- A negative n moves the other way. Because n is negated as an int,
  `movePointLeft(MIN)` behaves as `movePointRight(MIN)`.

| Expression | Result |
|---|---|
| `123.45.movePointLeft(2)`, `(-2)`, `(-5)` | `1.2345`, `12345`, `12345000` |
| `123.45.movePointRight(5)` | `12345000 (scale 0)` |
| `1E+5.movePointLeft(0)`, `.movePointLeft(2)` | `100000 (scale 0)`, `1000 (scale 0)` |
| `1E-5.movePointRight(2)` | `0.001` |
| `0.00.movePointRight(5)` | `0 (scale 0)` |
| `1.movePointLeft(MAX)` | `1E-2147483647` |
| `1.5.movePointLeft(MAX)`, `1.movePointRight(MIN)`, `1.movePointLeft(MIN)` | EX `Underflow` |
| `1E+5.movePointRight(MAX)`, `1E+5.movePointLeft(-MAX)` | EX `Overflow` |
| `1.movePointRight(MAX)` | EX `BigInteger would overflow supported range` |

Note that the scale of a `movePoint*` result is never negative. Use
`scaleByPowerOfTen` to keep the digits.

### 7.14 scaleByPowerOfTen(n)

The result is `[u, scale − n]`; the digits are unchanged.
- `123.45 → (5)` gives `1.2345E+7 (scale -3)`.
- `0.00 → (5)` gives `0E+3`.
- A resulting scale above `MAX` → `Underflow`: `1 → (MIN)`, `1.5 → (MIN+1)`.
- A resulting scale below `MIN` → `Overflow`: `1E+5 → (MAX)`.
- Zero saturates instead (§10.2).

### 7.15 ulp, precision

- `ulp()` = `[1, scale]`: `123.45` → `0.01`, `1E+5` → `1E+5`, `0.000` →
  `0.001`, `-7` → `1`.
- `precision()` is described in §2.

## 8. Comparison, equality, hashing

- `compareTo(o)` compares numerically and returns exactly −1, 0 or 1.
  - Values in the same cohort compare equal: `2.0` vs `2.00` → 0, and
    `0E+2` vs `0.00` → 0.
  - It works at the scale extremes: `1E+2147483647` vs `9E+2147483646` → 1.
- `equals(o)` is true only for a `BigDecimal` with equal value **and equal
  scale**.
  - `2.0` vs `2.00` → false; `0` vs `0.0` → false.
  - Any non-`BigDecimal`, a `BigInteger` included, → false. So does null.
- `max(o)` and `min(o)` return the receiver when `compareTo` gives 0. This is
  observable through the scale: `2.0.max(2.00)` → `2.0`, and
  `2.00.max(2.0)` → `2.00`.
- Through `Comparable.compareTo(def)`, a non-`BigDecimal` argument →
  `ClassCastException`. Example message:
  `class java.math.BigInteger cannot be cast to class java.math.BigDecimal (java.math.BigInteger and java.math.BigDecimal are in module java.base of loader 'bootstrap')`.
  The same pattern holds for `java.lang.String` and `java.lang.Integer`.

### 8.1 hashCode formula (inferred, verified)

The Javadoc says only that the hash is "a function of the unscaled value and
the scale". The observed formula, with 32-bit wrapping, is:

```
hashCode([u, s]) = 31 * H(u) + s       where H is BigInteger.hashCode (biginteger.md §6.1)
```

It was verified on 40000 random `BigDecimal`s, with no mismatch. Half had
values up to 300 bits and scales in −20..20; half had long-sized unscaled
values and arbitrary int scales (`probes/hash.out.txt`).

| value | scale | hashCode |
|---|---|---|
| `0`, `0.0`, `0.00`, `0E+3` | 0, 1, 2, −3 | 0, 1, 2, −3 |
| `1`, `1.0`, `1.00` | 0, 1, 2 | 31, 311, 3102 |
| `-1`, `-1.0` | 0, 1 | −31, −309 |
| `2.0`, `2.00` | 1, 2 | 621, 6202 |
| `1E+3`, `1000` | −3, 0 | 28, 31000 |
| `123.456`, `-123.456` | 3 | 3827139, −3827133 |
| `9223372036854775807` | 0 | 2147482656 |
| `-9223372036854775808` | 0 | −2147483648 |
| `1E-2147483647` | 2147483647 | −2147483618 |

## 9. Conversions

| Method | Result |
|---|---|
| `intValue()`, `longValue()`, `shortValue()`, `byteValue()` | the integer part, truncated toward zero, then reduced to its low 32/64/16/8 bits |
| `doubleValue()`, `floatValue()` | correctly rounded to nearest, ties to even; overflow → ±Infinity; underflow → a zero with the value's sign |
| `toBigInteger()` | the integer part, truncated toward zero |
| `toBigIntegerExact()` | the same, but a nonzero fraction → `ArithmeticException: Rounding necessary` |
| `byteValueExact()`, `shortValueExact()`, `intValueExact()`, `longValueExact()` | a nonzero fraction → `Rounding necessary`, checked **first**; otherwise a value out of range → `ArithmeticException: Overflow` |

- The conversion rules were verified on 200000 random values: `doubleValue()`
  ≡ `Double.parseDouble(toString())`, `floatValue()` ≡
  `Float.parseFloat(toString())`, and int/long ≡ the low bits of the truncated
  integer (`probes/conv-check.out.txt`).
- Examples:
  - `1E+10.intValue()` = 1410065408;
  - `1E+20.longValue()` = 7766279631452241920;
  - `300.7.byteValue()` = 44;
  - `-129.5.byteValue()` = 127;
  - `9007199254740993` → 9.007199254740992E15, but
    `9007199254740993.000000000000000000001` → 9.007199254740994E15. The
    exact value decides, not a first rounding to 17 digits.
  - `2.4703282292062327E-324` → 0.0, and `…328E-324` → 4.9E-324;
  - `-1E-400.doubleValue()` = −0.0;
  - `D("-0.000").doubleValue()` = 0.0, because there is no negative zero.
- Extremes that do not throw:
  - `1E+2147483647.intValue()` = 0 (10^n has n trailing zero bits);
  - `1E-2147483647.intValue()` = 0;
  - `1E+2147483647.doubleValue()` = Infinity;
  - `1E-2147483647.doubleValue()` = 0.0;
  - `0E±2147483647.intValueExact()` = 0.
- Extremes that throw:
  - `1E-2147483647.toBigInteger()` and `1E+2147483647.toBigInteger()` →
    `BigInteger would overflow supported range`;
  - `1E-2147483647.intValueExact()` → `Rounding necessary`;
  - `1E+2147483647.longValueExact()` → `Overflow`.
- Check order: `2147483648.5.intValueExact()` → `Rounding necessary`, not
  `Overflow`.

## 10. Behaviour at the scale limits

These cases are rare in practice, but they are deterministic and observable.
All errors are `ArithmeticException`.

### 10.1 Which message

| Situation | Message |
|---|---|
| exact `multiply`, `pow`, `scaleByPowerOfTen`, `movePoint*`: resulting scale > `MAX` | `Underflow` |
| the same operations: resulting scale < `MIN` | `Overflow` |
| `stripTrailingZeros`: scale < `MIN` | `Overflow` |
| context rounding pushes the scale **below `MIN`**: `95E+2147483647.round(mc(1))` and `9E+2147483648 + 1E+2147483648` with mc(1), both rounding to `1E+2147483649`. The message says `Underflow`, not `Overflow`. | `Underflow` |
| a context operation whose **exact** intermediate scale is out of range, in either direction, even when the rounded result would fit: `1E-2147483647 × 0.1` with mc(3) and `15E-2147483647 × 0.1` with mc(1) (above `MAX`); `1E+2147483648 × 10` with mc(1) and `1E+2147483648 / 0.1` with mc(3) (below `MIN`) | `Underflow` |
| `divide(mc)` working scale > `MAX` (§10.3) | `Overflow` |
| `add`/`subtract` whose operands' scales are more than about 2^31 apart: `1E+2147483647 + 1E-1`, `1E+2147483647 + 1E-2147483647` | `Underflow` |
| exact `add` that needs 10^(huge) to align scales: `1E-2147483647 + 1`, `1E-2147483647 + 1E-10` | `BigInteger would overflow supported range` |
| `setScale` with scale − newScale > `MAX` on a nonzero value | `Underflow` |
| `new BigDecimal(String[, mc])` scale out of range | `NumberFormatException: Exponent overflow.` |

The `String` constructor with a context applies its check after rounding
(§3.3). `multiply(mc)` checks before rounding.

### 10.2 Zero results saturate instead of throwing

When the result is zero and its preferred scale lies outside the int range,
the scale is clamped to `MAX` or `MIN`:

| Expression | Result |
|---|---|
| `0E-2147483647 × 0E-1`, `0E-2147483647 × 1E-1` | `0E-2147483647 (scale 2147483647)` |
| `0E+2147483647 × 1E+5` | `0E+2147483648 (scale -2147483648)` |
| `0E-2147483647 / 1E+5` (also with mc(3)) | `0E-2147483647 (scale 2147483647)` |
| `0E-1000 ^ 3000000`, `0E+1000 ^ 3000000` | scale `MAX`, scale `MIN` |
| `0.0.scaleByPowerOfTen(MIN)` | `0E-2147483647 (scale 2147483647)` |
| `0E-2147483647.movePointLeft(5)` | scale `MAX` |
| `0E-2147483647.divideToIntegralValue(1E+5)`, `.remainder(1E+5)` | scale `MAX` |

Counter-example: `0E-2147483647 + 1E+2147483647` with mc(3) → `Underflow`.

### 10.3 Quotients that are representable but still fail near `MAX`

**divide(divisor, mc) with p > 0 and a nonzero dividend.** Let ps be the
preferred scale. Let e = floor(log10(|u_this| / |u_divisor|)), the adjusted
exponent of the quotient of the unscaled values. The operation throws
`Overflow` whenever **ps + p − 1 − e > `MAX`**, even when the stripped result
would fit. This was measured for 7 digit-count combinations × p ∈ {1, 3, 10}
(`probes/bd-div-limits*.out.txt`).

- `1 / 1E+2147483646`, mc(1) → `1E-2147483646`, but mc(3) → EX `Overflow`.
- `1E-2147483644 / 3`, mc(3) → `3.33E-2147483645 (scale 2147483647)`. Here
  the working scale is exactly `MAX`.

**divide(divisor), exact.** `1 / 1E+N` gives the right result for
N ≤ 2147483642. For N ≥ 2147483643 it throws
`Non-terminating decimal expansion; no exact representable decimal result.`
The same holds for `1E-N / 2` with N ≥ 2147483643. Only one-digit operands
were measured; the general threshold was not pinned down.

On the negative side, `1E+2147483647 / 0.1` = `1E+2147483648 (scale MIN)`
works, both exact and with mc(3).

## 11. Exception catalogue

| Class | Message | Raised by |
|---|---|---|
| `ArithmeticException` | `Division by zero` | divide family, nonzero / 0; `pow(-n, mc)` of 0 |
| `ArithmeticException` | `Division undefined` | divide family, 0 / 0 |
| `ArithmeticException` | `Non-terminating decimal expansion; no exact representable decimal result.` | `divide` exact / p = 0; the §10.3 quirk |
| `ArithmeticException` | `Division impossible` | `divideToIntegralValue`, `remainder`, `divideAndRemainder` with context, when the integer part has more than p digits |
| `ArithmeticException` | `Rounding necessary` | `UNNECESSARY` with an inexact result; `setScale(int)`; `*ValueExact` and `toBigIntegerExact` with a fraction |
| `ArithmeticException` | `Invalid operation` | `pow` out-of-range n; `pow(n, mc)` digit checks |
| `ArithmeticException` | `Overflow` / `Underflow` | scale limits (§10.1); `*ValueExact` out of range (`Overflow`) |
| `ArithmeticException` | `BigInteger would overflow supported range` | the unscaled value or a needed power of ten is too large |
| `IllegalArgumentException` | `Digits < 0` | `pow(n, mc)` with p + elength + 1 > `MAX` |
| `NumberFormatException` | see §3.2; `Infinite or NaN` | String constructors; `valueOf(double)` |
| `NullPointerException` | see §12 | null arguments |
| `ClassCastException` | see §8 | `Comparable.compareTo(def)` with a foreign type |
| `OutOfMemoryError` | `too large to fit in a String` / `Java heap space` | `toPlainString` of extreme scales |

## 12. NullPointerException messages

The JVM's "helpful NPE" texts are reproduced verbatim so that error responses
can match (`probes/nulls.out.txt`). They name internal details of the JDK
build. An implementer may treat them as best-effort.

| Call | Message |
|---|---|
| `new BigDecimal(null)`, `new BigDecimal(null, mc)` | `Cannot invoke "String.toCharArray()" because "val" is null` |
| any method with a null `MathContext` (`add`, `subtract`, `multiply`, `divide`, `divideToIntegralValue`, `remainder`, `divideAndRemainder`, `round`, `plus`, `negate`, `abs`, `pow`, `new BigDecimal(s, null)`) | `Cannot read field "precision" because "mc" is null` |
| `add(null)` | `Cannot read field "intCompact" because "augend" is null` |
| `add(null, mc)` | `Cannot invoke "java.math.BigDecimal.signum()" because "augend" is null` |
| `subtract(null)` | `Cannot read field "intCompact" because "subtrahend" is null` |
| `subtract(null, mc)` | `Cannot invoke "java.math.BigDecimal.negate()" because "subtrahend" is null` |
| `multiply(null)`, `multiply(null, mc)` | `Cannot read field "scale" because "multiplicand" is null` |
| `divide(null)` | `Cannot invoke "java.math.BigDecimal.signum()" because "divisor" is null` |
| `divide(null, mc)`, `divideToIntegralValue(null)`, `remainder(null)`, `divideAndRemainder(null)` | `Cannot read field "scale" because "divisor" is null` |
| `divideToIntegralValue(null, mc)`, `remainder(null, mc)`, `divideAndRemainder(null, mc)` | `Cannot read field "intCompact" because "val" is null` |
| `compareTo(null)`, `max(null)`, `min(null)` | `Cannot read field "scale" because "val" is null` |
| `setScale(n, null)` | `Cannot read field "oldMode" because "roundingMode" is null` |
| `equals(null)` | returns `false` |

The same messages were observed for receivers `0`, `1` and a 30-digit value.

## 13. Javadoc vs observed

| Topic | Javadoc says | JDK does |
|---|---|---|
| `add(augend, mc)` | "If either number is zero and the precision setting is nonzero then the other number, rounded if necessary, is used as the result." | The general rule R1 with ps = max scale applies: `0E-5 + 1.234` with mc(10) → `1.23400`, not `1.234`. `1000 + 0.00` with mc(10) → `1000.00`. |
| `subtract(subtrahend, mc)` | "If this is zero then the result is `subtrahend.negate(mc)`." | `0.000 − 5` with mc(3) → `-5.00 (scale 2)`, but `5.negate(mc(3))` = `-5`. R1 applies. |
| `plus(mc)` | "A zero result will have a scale of 0." | Zero keeps its scale: `0.000.plus(mc(2))` = `0.000 (scale 3)`. |
| `remainder(…, mc)`, `divideAndRemainder(…, mc)` | throws "if the result is inexact but the rounding mode is UNNECESSARY" | Never observed. The integer part is exact, and `UNNECESSARY` behaves like any other mode. |
| `pow(n, mc)` | "within two ulps"; describes X3.274 | Matches X3.274 exactly (§7.9). The result is not always correctly rounded. |
| `divide` near `MAX` | representable quotients are returned | Some representable quotients throw `Overflow` or non-terminating (§10.3). |
| `setScale(MIN, DOWN)` on a nonzero value | value `0E+2147483648` is representable | `Underflow` |
| `hashCode` | formula unspecified | `31*H(u) + s` (§8.1) |
| String constructor | the scale must be in int range | For the context variant, it is checked after rounding (§3.3). |

## 14. Painless-side notes (not JDK behaviour; for orientation only)

- Painless `==` on two objects calls `equals`. For `BigDecimal` it is
  therefore scale-sensitive: `2.0 == 2.00` is false. `===` is identity.
  Identity results, e.g. `ONE.plus() === ONE` being true, are not part of
  this contract; `probes/misc.out.txt` records them for information.
- Arithmetic operators (`+`, `*` and so on) do not apply to `BigDecimal` in
  Painless. Only the whitelisted methods do.
- Whitelist resolution by arity affects `valueOf` (§4).

## 15. Probe index (`probes/`)

| File | Content |
|---|---|
| `bd-parse.*`, `bd-parse-len.*` | String constructors, error messages, the 18-character rule |
| `bd-arith.*` | add/subtract/multiply/negate/plus/round/setScale/stripTrailingZeros/movePoint/scaleByPowerOfTen/ulp/pow/compare |
| `bd-div.*`, `bd-div-limits*.jsh` | the divide family; scale-limit thresholds |
| `bd-conv.*`, `conv-check.jsh`, `valueof-check.jsh` | conversions, `valueOf(double)` |
| `bd-tostring.jsh`, `string-check.jsh` | string-form grid and model check |
| `rounding.jsh` | rounding-mode tables |
| `model-check.jsh` | the R0/R1/§7.5/§7.6 model vs the JDK, 60000 cases per operation |
| `bd-pow-mc.jsh` | X3.274 model vs `pow(n, mc)` |
| `bd-random.jsh` | 2520 random golden cases (seed 19961103), one line per case: `op<TAB>operands<TAB>=> result` |
| `hash.jsh` | `hashCode` formulas, 60000 values checked |
| `zero-scale.*`, `misc.*`, `nulls.*` | saturation, check order, identity, NPE texts |
