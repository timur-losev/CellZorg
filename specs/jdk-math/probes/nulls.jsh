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
h("# == null arguments: NullPointerException messages (JVM \"helpful NPE\" texts) ==");
p("new BigDecimal((String) null)", () -> new BigDecimal((String) null));
p("new BigDecimal((String) null, mc(5))", () -> new BigDecimal((String) null, mc(5)));
p("new BigDecimal(\"1\", (MathContext) null)", () -> new BigDecimal("1", (MathContext) null));
p("D(\"1\").abs((MathContext) null)", () -> D("1").abs((MathContext) null));
p("D(\"1\").add(null)", () -> D("1").add(null));
p("D(\"1\").add(D(\"1\"), null)", () -> D("1").add(D("1"), null));
p("D(\"1\").add(null, mc(5))", () -> D("1").add(null, mc(5)));
p("D(\"1\").compareTo(null)", () -> D("1").compareTo(null));
p("D(\"1\").divide((BigDecimal) null)", () -> D("1").divide((BigDecimal) null));
p("D(\"1\").divide(null, mc(5))", () -> D("1").divide(null, mc(5)));
p("D(\"1\").divide(D(\"1\"), (MathContext) null)", () -> D("1").divide(D("1"), (MathContext) null));
p("D(\"1\").divideAndRemainder(null)", () -> D("1").divideAndRemainder(null));
p("D(\"1\").divideAndRemainder(null, mc(5))", () -> D("1").divideAndRemainder(null, mc(5)));
p("D(\"1\").divideAndRemainder(D(\"1\"), null)", () -> D("1").divideAndRemainder(D("1"), null));
p("D(\"1\").divideToIntegralValue(null)", () -> D("1").divideToIntegralValue(null));
p("D(\"1\").divideToIntegralValue(null, mc(5))", () -> D("1").divideToIntegralValue(null, mc(5)));
p("D(\"1\").divideToIntegralValue(D(\"1\"), null)", () -> D("1").divideToIntegralValue(D("1"), null));
p("D(\"1\").max(null)", () -> D("1").max(null));
p("D(\"1\").min(null)", () -> D("1").min(null));
p("D(\"1\").multiply(null)", () -> D("1").multiply(null));
p("D(\"1\").multiply(null, mc(5))", () -> D("1").multiply(null, mc(5)));
p("D(\"1\").multiply(D(\"1\"), null)", () -> D("1").multiply(D("1"), null));
p("D(\"1\").negate(null)", () -> D("1").negate(null));
p("D(\"1\").plus(null)", () -> D("1").plus(null));
p("D(\"1\").pow(2, null)", () -> D("1").pow(2, null));
p("D(\"1\").remainder(null)", () -> D("1").remainder(null));
p("D(\"1\").remainder(null, mc(5))", () -> D("1").remainder(null, mc(5)));
p("D(\"1\").remainder(D(\"1\"), null)", () -> D("1").remainder(D("1"), null));
p("D(\"1\").round(null)", () -> D("1").round(null));
p("D(\"1\").setScale(0, (RoundingMode) null)", () -> D("1").setScale(0, (RoundingMode) null));
p("D(\"1\").subtract(null)", () -> D("1").subtract(null));
p("D(\"1\").subtract(null, mc(5))", () -> D("1").subtract(null, mc(5)));
p("D(\"1\").subtract(D(\"1\"), null)", () -> D("1").subtract(D("1"), null));
p("D(\"1\").equals(null)", () -> D("1").equals(null));
p("D(\"0\").add(null)", () -> D("0").add(null));
p("D(\"123456789012345678901234567890\").add(null)", () -> D("123456789012345678901234567890").add(null));
p("D(\"123456789012345678901234567890\").compareTo(null)", () -> D("123456789012345678901234567890").compareTo(null));
p("D(\"123456789012345678901234567890\").multiply(null)", () -> D("123456789012345678901234567890").multiply(null));
p("D(\"123456789012345678901234567890\").divide((BigDecimal) null)", () -> D("123456789012345678901234567890").divide((BigDecimal) null));
p("D(\"1\").max(D(\"1\"))", () -> D("1").max(D("1")));
p("new BigInteger((String) null)", () -> new BigInteger((String) null));
p("new BigInteger((String) null, 10)", () -> new BigInteger((String) null, 10));
p("I(\"1\").add(null)", () -> I("1").add(null));
p("I(\"1\").and(null)", () -> I("1").and(null));
p("I(\"1\").andNot(null)", () -> I("1").andNot(null));
p("I(\"1\").compareTo(null)", () -> I("1").compareTo(null));
p("I(\"1\").divide(null)", () -> I("1").divide(null));
p("I(\"1\").divideAndRemainder(null)", () -> I("1").divideAndRemainder(null));
p("I(\"1\").gcd(null)", () -> I("1").gcd(null));
p("I(\"1\").max(null)", () -> I("1").max(null));
p("I(\"1\").min(null)", () -> I("1").min(null));
p("I(\"1\").mod(null)", () -> I("1").mod(null));
p("I(\"1\").modInverse(null)", () -> I("1").modInverse(null));
p("I(\"1\").modPow(null, I(\"5\"))", () -> I("1").modPow(null, I("5")));
p("I(\"1\").modPow(I(\"2\"), null)", () -> I("1").modPow(I("2"), null));
p("I(\"1\").multiply(null)", () -> I("1").multiply(null));
p("I(\"1\").or(null)", () -> I("1").or(null));
p("I(\"1\").remainder(null)", () -> I("1").remainder(null));
p("I(\"1\").subtract(null)", () -> I("1").subtract(null));
p("I(\"1\").xor(null)", () -> I("1").xor(null));
p("I(\"1\").equals(null)", () -> I("1").equals(null));
p("I(\"0\").add(null)", () -> I("0").add(null));
p("I(\"0\").multiply(null)", () -> I("0").multiply(null));
p("I(\"0\").subtract(null)", () -> I("0").subtract(null));
p("I(\"123456789012345678901234567890\").add(null)", () -> I("123456789012345678901234567890").add(null));
p("I(\"123456789012345678901234567890\").divide(null)", () -> I("123456789012345678901234567890").divide(null));
p("I(\"123456789012345678901234567890\").remainder(null)", () -> I("123456789012345678901234567890").remainder(null));
p("new MathContext(5, null)", () -> new MathContext(5, null));
p("RoundingMode.valueOf((String) null)", () -> RoundingMode.valueOf((String) null));
p("HALF_UP.compareTo(null)", () -> HALF_UP.compareTo(null));
/exit
