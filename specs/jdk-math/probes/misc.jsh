// Probe prelude: helpers only. Exercises the public java.math API, prints results.
import java.math.*;
import java.util.*;
import static java.math.RoundingMode.*;
interface X { Object run() throws Throwable; }
static BigDecimal D(String s) { return new BigDecimal(s); }
static BigInteger I(String s) { return new BigInteger(s); }
static BigInteger I(String s, int r) { return new BigInteger(s, r); }
static MathContext mc(int p) { return new MathContext(p); }
static MathContext mc(int p, RoundingMode r) { return new MathContext(p, r); }
static String hex(byte[] b) { StringBuilder sb = new StringBuilder("bytes["); for (int i = 0; i < b.length; i++) { if (i > 0) sb.append(' '); sb.append(String.format("%02x", b[i] & 0xff)); } return sb.append(']').toString(); }
static String fmt(Object o) {
  if (o == null) return "null";
  if (o instanceof BigDecimal d) return d.toString() + " (scale " + d.scale() + ")";
  if (o instanceof BigDecimal[] a) return "[" + fmt(a[0]) + ", " + fmt(a[1]) + "]";
  if (o instanceof BigInteger[] a) return "[" + a[0] + ", " + a[1] + "]";
  if (o instanceof byte[] b) return hex(b);
  if (o instanceof Object[] a) return Arrays.toString(a);
  if (o instanceof Long l) return l + "L";
  if (o instanceof Short s) return "(short)" + s;
  if (o instanceof Byte b) return "(byte)" + b;
  if (o instanceof Float f) return f + "f";
  if (o instanceof Double d) return d + "d";
  if (o instanceof String s) return "\"" + s + "\"";
  return String.valueOf(o);
}
static void p(String e, X x) {
  String r;
  try { r = fmt(x.run()); }
  catch (Throwable t) { r = "EX " + t.getClass().getName() + ": " + t.getMessage(); }
  System.out.println(e + "\t" + r);
}
static void h(String s) { System.out.println(s); }
h("# == check order when several argument problems coexist ==");
p("D(\"2147483648.5\").intValueExact()", () -> D("2147483648.5").intValueExact());
p("D(\"-9223372036854775809.5\").longValueExact()", () -> D("-9223372036854775809.5").longValueExact());
p("D(\"128.5\").byteValueExact()", () -> D("128.5").byteValueExact());
p("D(\"1E+2147483647\").longValueExact()", () -> D("1E+2147483647").longValueExact());
p("D(\"1.5\").pow(-1, mc(0))", () -> D("1.5").pow(-1, mc(0)));
p("D(\"1.5\").pow(1000000000, mc(0))", () -> D("1.5").pow(1000000000, mc(0)));
p("D(\"1.5\").pow(1000000000, mc(0, UNNECESSARY))", () -> D("1.5").pow(1000000000, mc(0, UNNECESSARY)));
p("D(\"0\").pow(-1, mc(0))", () -> D("0").pow(-1, mc(0)));
p("D(\"0\").pow(-1000000000, mc(5))", () -> D("0").pow(-1000000000, mc(5)));
p("D(\"0\").pow(-123456, mc(5))", () -> D("0").pow(-123456, mc(5)));
p("D(\"0\").pow(-12345, mc(5))", () -> D("0").pow(-12345, mc(5)));
p("D(\"0\").divide(D(\"0\"), mc(3, UNNECESSARY))", () -> D("0").divide(D("0"), mc(3, UNNECESSARY)));
p("D(\"1\").divide(D(\"0\"), mc(3, UNNECESSARY))", () -> D("1").divide(D("0"), mc(3, UNNECESSARY)));
p("D(\"0\").divideToIntegralValue(D(\"0\"), mc(1))", () -> D("0").divideToIntegralValue(D("0"), mc(1)));
p("D(\"0\").remainder(D(\"0\"), mc(1))", () -> D("0").remainder(D("0"), mc(1)));
p("D(\"0\").divideAndRemainder(D(\"0\"))", () -> D("0").divideAndRemainder(D("0")));
p("D(\"1.25\").setScale(1, UNNECESSARY)", () -> D("1.25").setScale(1, UNNECESSARY));
p("D(\"1.25\").setScale(Integer.MIN_VALUE, UNNECESSARY)", () -> D("1.25").setScale(Integer.MIN_VALUE, UNNECESSARY));
p("I(\"0\").modPow(I(\"-1\"), I(\"0\"))", () -> I("0").modPow(I("-1"), I("0")));
p("I(\"2\").modPow(I(\"-1\"), I(\"4\"))", () -> I("2").modPow(I("-1"), I("4")));
p("I(\"0\").modInverse(I(\"0\"))", () -> I("0").modInverse(I("0")));
p("I(\"0\").divide(I(\"0\"))", () -> I("0").divide(I("0")));
p("I(\"0\").mod(I(\"-5\"))", () -> I("0").mod(I("-5")));
p("I(\"-1\").pow(-1)", () -> I("-1").pow(-1));
p("I(\"\", 1)", () -> I("", 1));
p("I(\"x\", 37)", () -> I("x", 37));
h("# == Comparable.compareTo(def) with a foreign type (Painless whitelists compareTo(def) on Comparable) ==");
p("((Comparable) D(\"1\")).compareTo(I(\"1\"))", () -> ((Comparable) D("1")).compareTo(I("1")));
p("((Comparable) I(\"1\")).compareTo(D(\"1\"))", () -> ((Comparable) I("1")).compareTo(D("1")));
p("((Comparable) D(\"1\")).compareTo(\"1\")", () -> ((Comparable) D("1")).compareTo("1"));
p("((Comparable) D(\"1\")).compareTo(1)", () -> ((Comparable) D("1")).compareTo(1));
p("((Comparable) HALF_UP).compareTo(\"HALF_UP\")", () -> ((Comparable) HALF_UP).compareTo("HALF_UP"));
p("((Comparable) D(\"1\")).compareTo(null)", () -> ((Comparable) D("1")).compareTo(null));
h("# == identity of results (observable with Painless ===) ==");
p("BigDecimal.valueOf(0.0) == BigDecimal.valueOf(0.0)", () -> BigDecimal.valueOf(0.0) == BigDecimal.valueOf(0.0));
p("D(\"1.5\").plus() == D(\"1.5\").plus()", () -> D("1.5").plus() == D("1.5").plus());
p("BigDecimal.ONE.plus() == BigDecimal.ONE", () -> BigDecimal.ONE.plus() == BigDecimal.ONE);
p("BigDecimal.ONE.plus(mc(5)) == BigDecimal.ONE", () -> BigDecimal.ONE.plus(mc(5)) == BigDecimal.ONE);
p("BigDecimal.ONE.round(mc(5)) == BigDecimal.ONE", () -> BigDecimal.ONE.round(mc(5)) == BigDecimal.ONE);
p("BigDecimal.ONE.round(mc(0)) == BigDecimal.ONE", () -> BigDecimal.ONE.round(mc(0)) == BigDecimal.ONE);
p("BigDecimal.ONE.abs() == BigDecimal.ONE", () -> BigDecimal.ONE.abs() == BigDecimal.ONE);
p("BigDecimal.ONE.abs(mc(5)) == BigDecimal.ONE", () -> BigDecimal.ONE.abs(mc(5)) == BigDecimal.ONE);
p("BigDecimal.ONE.setScale(0) == BigDecimal.ONE", () -> BigDecimal.ONE.setScale(0) == BigDecimal.ONE);
p("BigDecimal.ONE.setScale(0, UP) == BigDecimal.ONE", () -> BigDecimal.ONE.setScale(0, UP) == BigDecimal.ONE);
p("BigDecimal.ONE.stripTrailingZeros() == BigDecimal.ONE", () -> BigDecimal.ONE.stripTrailingZeros() == BigDecimal.ONE);
p("BigDecimal.TEN.max(BigDecimal.ONE) == BigDecimal.TEN", () -> BigDecimal.TEN.max(BigDecimal.ONE) == BigDecimal.TEN);
p("BigDecimal.TEN.min(BigDecimal.TEN.setScale(1)) == BigDecimal.TEN", () -> BigDecimal.TEN.min(BigDecimal.TEN.setScale(1)) == BigDecimal.TEN);
p("BigDecimal.ONE.movePointLeft(0) == BigDecimal.ONE", () -> BigDecimal.ONE.movePointLeft(0) == BigDecimal.ONE);
p("BigDecimal.ONE.scaleByPowerOfTen(0) == BigDecimal.ONE", () -> BigDecimal.ONE.scaleByPowerOfTen(0) == BigDecimal.ONE);
p("BigDecimal.ONE.add(BigDecimal.ZERO) == BigDecimal.ONE", () -> BigDecimal.ONE.add(BigDecimal.ZERO) == BigDecimal.ONE);
p("BigDecimal.ONE.multiply(BigDecimal.ONE) == BigDecimal.ONE", () -> BigDecimal.ONE.multiply(BigDecimal.ONE) == BigDecimal.ONE);
p("BigDecimal.ZERO.negate() == BigDecimal.ZERO", () -> BigDecimal.ZERO.negate() == BigDecimal.ZERO);
p("D(\"0.000\").stripTrailingZeros() == BigDecimal.ZERO", () -> D("0.000").stripTrailingZeros() == BigDecimal.ZERO);
p("D(\"1\").pow(0) == BigDecimal.ONE", () -> D("1").pow(0) == BigDecimal.ONE);
p("BigInteger.ONE.abs() == BigInteger.ONE", () -> BigInteger.ONE.abs() == BigInteger.ONE);
p("BigInteger.ONE.shiftLeft(0) == BigInteger.ONE", () -> BigInteger.ONE.shiftLeft(0) == BigInteger.ONE);
p("BigInteger.ONE.add(BigInteger.ZERO) == BigInteger.ONE", () -> BigInteger.ONE.add(BigInteger.ZERO) == BigInteger.ONE);
p("BigInteger.ZERO.add(BigInteger.ONE) == BigInteger.ONE", () -> BigInteger.ZERO.add(BigInteger.ONE) == BigInteger.ONE);
p("BigInteger.TEN.max(BigInteger.ONE) == BigInteger.TEN", () -> BigInteger.TEN.max(BigInteger.ONE) == BigInteger.TEN);
p("BigInteger.TEN.max(BigInteger.valueOf(10)) == BigInteger.TEN", () -> BigInteger.TEN.max(BigInteger.valueOf(10)) == BigInteger.TEN);
p("BigInteger.TEN.min(BigInteger.valueOf(10)) == BigInteger.TEN", () -> BigInteger.TEN.min(BigInteger.valueOf(10)) == BigInteger.TEN);
p("BigInteger.ONE.pow(1) == BigInteger.ONE", () -> BigInteger.ONE.pow(1) == BigInteger.ONE);
p("BigInteger.ONE.multiply(BigInteger.ONE) == BigInteger.ONE", () -> BigInteger.ONE.multiply(BigInteger.ONE) == BigInteger.ONE);
p("I(\"12345678901234567890\").negate().negate() == I(\"12345678901234567890\")", () -> I("12345678901234567890").negate().negate() == I("12345678901234567890"));
p("I(\"5\").setBit(0) == I(\"5\")", () -> I("5").setBit(0) == I("5"));
p("BigDecimal.ONE.toBigInteger() == BigInteger.ONE", () -> BigDecimal.ONE.toBigInteger() == BigInteger.ONE);
p("D(\"2\").toBigInteger() == BigInteger.TWO", () -> D("2").toBigInteger() == BigInteger.TWO);
p("I(\"1\").equals(BigInteger.ONE)", () -> I("1").equals(BigInteger.ONE));
h("# == ZERO/ONE/TEN fields ==");
p("BigDecimal.ZERO", () -> BigDecimal.ZERO);
p("BigDecimal.ONE", () -> BigDecimal.ONE);
p("BigDecimal.TEN", () -> BigDecimal.TEN);
p("BigDecimal.TEN.precision()", () -> BigDecimal.TEN.precision());
/exit
