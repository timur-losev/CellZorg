# JDK `java.math.MathContext` and `java.math.RoundingMode` as Painless exposes them: behavioural spec

Method: **clean-room, black-box**. No JDK source code was read. That excludes
`src.zip`, the OpenJDK repositories and their mirrors, decompiled or
disassembled classes, and anything inside the JDK's `lib/modules`. Every rule
below comes from one of two places:

- the public Java SE 25 API Javadoc on docs.oracle.com, for `MathContext`,
  `RoundingMode`, `BigDecimal`, `java.lang.Number` and `Comparable`;
- the observed behaviour of the JDK bundled with the Elasticsearch 9.6.0
  distribution, probed with its `jshell`.

Where the two disagree, both are recorded and the observed behaviour wins.

The JDK observed (`sources/es-dist/elasticsearch-9.6.0/jdk`). `java -version`:

```
openjdk version "27.0.1.1" 2026-11-17
OpenJDK Runtime Environment (build 27.0.1.1+4-22)
OpenJDK 64-Bit Server VM (build 27.0.1.1+4-22, mixed mode, sharing)
```

Companion documents:
- `biginteger.md`;
- `bigdecimal.md`, which also holds the rounding and scale framework that uses
  these two classes.

Conventions:
- Probe scripts and raw outputs are in `probes/`; see `probes/run-all.sh`.
  Expressions in the `.exprs` files are Java, and they use these helpers:
  - `D("x")` = `new BigDecimal("x")`;
  - `I("x")` = `new BigInteger("x")`;
  - `mc(p)` = `new MathContext(p)`;
  - `mc(p, M)` = `new MathContext(p, RoundingMode.M)`.

  Output lines are `expression<TAB>result`. A thrown exception prints as
  `EX <class>: <getMessage()>`.
- "Message" always means the exact `getMessage()` text. A message shown as
  `null` means `getMessage()` returned null.
- `MAX` = `Integer.MAX_VALUE` = 2147483647. `MIN` = `Integer.MIN_VALUE`.

---

## 1. What Painless exposes

From `modules/lang-painless/src/main/resources/org/elasticsearch/painless/java.math.txt`
and `java.lang.txt`:

| Class | Members whitelisted |
|---|---|
| `MathContext` | fields `DECIMAL32`, `DECIMAL64`, `DECIMAL128`, `UNLIMITED`; constructors `(int)` and `(int, RoundingMode)`; `getPrecision()`, `getRoundingMode()`; from `Object`: `equals`, `hashCode`, `toString` |
| `RoundingMode` | the 8 constants; static `valueOf(String)`, `values()`; from `Enum`: `name()`, `ordinal()`, `compareTo(Enum)`; from `Comparable`: `compareTo(def)`; from `Object`: `equals`, `hashCode`, `toString` |

Not exposed, so not specified here: `MathContext(String)` and
`RoundingMode.valueOf(int)`.

## 2. MathContext

### 2.1 Constants

| Field | `getPrecision()` | `getRoundingMode()` | `toString()` |
|---|---|---|---|
| `UNLIMITED` | 0 | `HALF_UP` | `precision=0 roundingMode=HALF_UP` |
| `DECIMAL32` | 7 | `HALF_EVEN` | `precision=7 roundingMode=HALF_EVEN` |
| `DECIMAL64` | 16 | `HALF_EVEN` | `precision=16 roundingMode=HALF_EVEN` |
| `DECIMAL128` | 34 | `HALF_EVEN` | `precision=34 roundingMode=HALF_EVEN` |

The constants carry precision only. No exponent range is applied: the
Javadoc says so, and `1E+40/3` under `DECIMAL32` gives `3.333333E+39`.

### 2.2 Constructors

| Call | Result |
|---|---|
| `new MathContext(p)` | precision `p`, rounding mode `HALF_UP` |
| `new MathContext(p, m)` | precision `p`, rounding mode `m` |
| `p` from 0 to `MAX` | accepted; `new MathContext(MAX, UNNECESSARY)` works |
| `p < 0` | `IllegalArgumentException`, message `Digits < 0` |
| `m == null`, `p >= 0` | `NullPointerException`, message `null RoundingMode` |
| `p < 0` and `m == null` | `IllegalArgumentException`, message `Digits < 0` (precision is checked first) |

Precision 0 means unlimited: operations are exact (`bigdecimal.md` §6).

### 2.3 toString

`toString()` gives `"precision=" + p + " roundingMode=" + m.name()`. There is
a single space between the two words and no surrounding whitespace. `p` is
in decimal with no grouping, e.g. `precision=2147483647 roundingMode=UNNECESSARY`.

### 2.4 equals

`a.equals(b)` is true if and only if `b` is a `MathContext` with the same
precision and the same rounding mode.

- `new MathContext(7, HALF_EVEN).equals(DECIMAL32)` → `true`. It is a
  different object (`==` is false).
- `new MathContext(7).equals(DECIMAL32)` → `false`, because the rounding modes
  differ.
- `new MathContext(0, HALF_UP).equals(UNLIMITED)` → `true`.
- `new MathContext(0, HALF_EVEN).equals(UNLIMITED)` → `false`.
- Equality to `null` or to a `String` is `false`.

### 2.5 hashCode: non-deterministic

The Javadoc does not define a formula. Observed (`probes/mc-hash.out.txt`,
`mc-hash2.out.txt`, `mc-rm.out.txt`):

- `new MathContext(p, m).hashCode()` = `p + K(m)`, with 32-bit wrapping. For
  every rounding mode, each step of 1 in precision changes the hash by exactly
  +1. Data points: p = 0, 1, 2, 3, 7, 16, 34, 1000 and `MAX`.
- `K(m)` is a per-process constant for each rounding mode:
  - it changes between JVM runs and with JVM flags (e.g. `-Xshare:off`);
  - it is not `m.hashCode()`, `31*m.hashCode()`, `m.hashCode() ^ …`,
    `m.hashCode() << 2`, or `m.name().hashCode()`, all of which were tested;
  - it behaves like an identity hash.
- Two equal contexts in the same process have equal hashes.

**Implementer guidance:** no fixed value can be "right". Any per-process value
is acceptable if it agrees with `equals`. A deterministic choice, e.g.
`p + 31*ordinal`, is indistinguishable from the JDK by any script that does
not compare against a captured JDK run.

## 3. RoundingMode

### 3.1 Constants, order, names

| Constant | `ordinal()` | `name()` / `toString()` |
|---|---|---|
| `UP` | 0 | `UP` |
| `DOWN` | 1 | `DOWN` |
| `CEILING` | 2 | `CEILING` |
| `FLOOR` | 3 | `FLOOR` |
| `HALF_UP` | 4 | `HALF_UP` |
| `HALF_DOWN` | 5 | `HALF_DOWN` |
| `HALF_EVEN` | 6 | `HALF_EVEN` |
| `UNNECESSARY` | 7 | `UNNECESSARY` |

- `values()` returns the 8 constants in ordinal order, as a new array on every
  call (`values() == values()` is false).
- `Arrays.toString(values())` = `[UP, DOWN, CEILING, FLOOR, HALF_UP, HALF_DOWN, HALF_EVEN, UNNECESSARY]`.

### 3.2 compareTo, equals, hashCode

- `a.compareTo(b)` = `a.ordinal() - b.ordinal()`. It is **not** clamped to
  −1/0/1: `UP.compareTo(UNNECESSARY)` = `-7`, `UNNECESSARY.compareTo(UP)` = `7`,
  `HALF_UP.compareTo(DOWN)` = `3`.
- `compareTo(null)` → `NullPointerException`, message
  `Cannot invoke "Object.getClass()" because "other" is null`.
- Through `Comparable.compareTo(def)` with a non-`RoundingMode` argument, e.g.
  a String: `ClassCastException`, message
  `class java.lang.String cannot be cast to class java.lang.Enum (java.lang.String and java.lang.Enum are in module java.base of loader 'bootstrap')`.
- `equals` is identity. `HALF_UP.equals("HALF_UP")` is false.
- `hashCode()` is the identity hash: `System.identityHashCode(x)` = `x.hashCode()`.
  It varies between runs.

### 3.3 valueOf(String)

| Input | Result |
|---|---|
| exact constant name, e.g. `"HALF_UP"` | the constant |
| any other string: wrong case, surrounding spaces, `""`, `"ROUND_HALF_UP"` | `IllegalArgumentException`, message `No enum constant java.math.RoundingMode.` + the input verbatim |
| `null` | `NullPointerException`, message `Name is null` |

Examples of messages:
- `No enum constant java.math.RoundingMode.half_up`
- `No enum constant java.math.RoundingMode. HALF_UP` (leading space kept)
- `No enum constant java.math.RoundingMode.HALF_UP ` (trailing space kept)
- `No enum constant java.math.RoundingMode.` (for `""`)

## 4. Rounding semantics

The Javadoc defines these modes, and they were confirmed black-box
(`probes/rounding.out.txt`). Rounding removes a *discarded fraction* f
(0 ≤ f < 1, in units of the last kept digit) from a magnitude. "Increment"
means adding one unit in the last kept place, away from zero.

| Mode | Rule |
|---|---|
| `UP` | increment if f > 0 |
| `DOWN` | never increment (truncate) |
| `CEILING` | as `UP` for positive values, as `DOWN` for negative values |
| `FLOOR` | as `DOWN` for positive values, as `UP` for negative values |
| `HALF_UP` | increment if f ≥ ½ |
| `HALF_DOWN` | increment if f > ½ |
| `HALF_EVEN` | increment if f > ½, or if f = ½ and the last kept digit is odd |
| `UNNECESSARY` | if f > 0: `ArithmeticException`, message `Rounding necessary`; otherwise no change |

Notes:
- f is exact. `0.5000000000000000001` rounds as more than ½ under `HALF_DOWN`.
  `4.500000000000000000000000000000000001` rounds to 5 under `HALF_EVEN`.
- A zero result has no sign. `-0.5` under `DOWN` gives `0`, and under
  `HALF_EVEN` gives `0`.

### 4.1 setScale(0, mode)

| value | UP | DOWN | CEILING | FLOOR | HALF_UP | HALF_DOWN | HALF_EVEN | UNNECESSARY |
|---|---|---|---|---|---|---|---|---|
| 5.5 | 6 | 5 | 6 | 5 | 6 | 5 | 6 | EX |
| 2.5 | 3 | 2 | 3 | 2 | 3 | 2 | 2 | EX |
| 1.6 | 2 | 1 | 2 | 1 | 2 | 2 | 2 | EX |
| 1.1 | 2 | 1 | 2 | 1 | 1 | 1 | 1 | EX |
| 1.0 | 1 | 1 | 1 | 1 | 1 | 1 | 1 | 1 |
| -1.0 | -1 | -1 | -1 | -1 | -1 | -1 | -1 | -1 |
| -1.1 | -2 | -1 | -1 | -2 | -1 | -1 | -1 | EX |
| -1.6 | -2 | -1 | -1 | -2 | -2 | -2 | -2 | EX |
| -2.5 | -3 | -2 | -2 | -3 | -3 | -2 | -2 | EX |
| -5.5 | -6 | -5 | -5 | -6 | -6 | -5 | -6 | EX |
| 0.5 | 1 | 0 | 1 | 0 | 1 | 0 | 0 | EX |
| -0.5 | -1 | 0 | 0 | -1 | -1 | 0 | 0 | EX |
| -0.01 | -1 | 0 | 0 | -1 | 0 | 0 | 0 | EX |
| 9.5 | 10 | 9 | 10 | 9 | 10 | 9 | 10 | EX |
| 4.50 | 5 | 4 | 5 | 4 | 5 | 4 | 4 | EX |
| 3.51 | 4 | 3 | 4 | 3 | 4 | 4 | 4 | EX |

EX = `ArithmeticException: Rounding necessary`. More rows, including
30-digit values, are in `probes/rounding.out.txt`.

### 4.2 round(new MathContext(2, mode))

| value | UP | DOWN | CEILING | FLOOR | HALF_UP | HALF_DOWN | HALF_EVEN | UNNECESSARY |
|---|---|---|---|---|---|---|---|---|
| 1.25 | 1.3 | 1.2 | 1.3 | 1.2 | 1.3 | 1.2 | 1.2 | EX |
| 1.35 | 1.4 | 1.3 | 1.4 | 1.3 | 1.4 | 1.3 | 1.4 | EX |
| -1.25 | -1.3 | -1.2 | -1.2 | -1.3 | -1.3 | -1.2 | -1.2 | EX |
| 125 | 1.3E+2 | 1.2E+2 | 1.3E+2 | 1.2E+2 | 1.3E+2 | 1.2E+2 | 1.2E+2 | EX |
| 9.95 | 10 | 9.9 | 10 | 9.9 | 10 | 9.9 | 10 | EX |
| 99.5 | 1.0E+2 | 99 | 1.0E+2 | 99 | 1.0E+2 | 99 | 1.0E+2 | EX |
| 120 | 1.2E+2 | 1.2E+2 | 1.2E+2 | 1.2E+2 | 1.2E+2 | 1.2E+2 | 1.2E+2 | 1.2E+2 |
| 0.000000 | 0.000000 | 0.000000 | 0.000000 | 0.000000 | 0.000000 | 0.000000 | 0.000000 | 0.000000 |

Two points to note:
- `120` rounded to 2 digits becomes `1.2E+2` (scale −1) in every mode,
  `UNNECESSARY` included. Dropping a trailing zero digit is not inexact.
- Rounding that carries into a new digit keeps exactly `p` digits: `99.5` →
  `1.0E+2`, not `100`.

The full precision-and-scale framework is in `bigdecimal.md` §6.

## 5. Precision edge cases

These cases interact with `BigDecimal` (`probes/mc-rm.out.txt`).

| Call | Result |
|---|---|
| `D("123.456").round(new MathContext(MAX))` | `123.456` (no rounding needed) |
| `D("123.456").add(D("1"), new MathContext(MAX))` | `124.456` |
| `D("1").divide(D("3"), new MathContext(MAX))` | `ArithmeticException: BigInteger would overflow supported range` |
| `D("2").divide(D("4"), new MathContext(MAX))` | same exception, even though the quotient 0.5 is exact |
| `D("1.5").pow(3, new MathContext(MAX))` | `IllegalArgumentException: Digits < 0` |
| `D("1.5").pow(3, new MathContext(MAX - 1))` | `IllegalArgumentException: Digits < 0` |
| `D("1.5").pow(3, new MathContext(999999999))` | `3.375` |

- `pow(n, mc)` builds a working context of `p + elength + 1` digits
  (`bigdecimal.md` §7.9). When that sum exceeds `MAX`, it surfaces as the
  `MathContext` constructor's `Digits < 0` error.
- `divide` with an astronomically large precision fails because the quotient
  would be carried to that many digits.
