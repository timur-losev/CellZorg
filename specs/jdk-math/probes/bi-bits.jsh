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
// BigInteger bit operations over a fixed value set.
BigInteger[] V = {
  I("0"), I("1"), I("-1"), I("5"), I("-5"), I("255"), I("-256"), I("-255"),
  I("2147483648"), I("-2147483648"), I("4294967295"), I("-4294967296"),
  I("18446744073709551615"), I("-18446744073709551616"), I("-9223372036854775808"),
  BigInteger.ONE.shiftLeft(100).add(I("12345")), BigInteger.ONE.shiftLeft(100).negate().subtract(BigInteger.ONE),
  BigInteger.ONE.shiftLeft(96).negate()
};
h("# == unary: not, bitCount, bitLength, getLowestSetBit, toByteArray ==");
for (BigInteger v : V) {
  h(v + "\tnot=" + v.not() + "\tbitCount=" + v.bitCount() + "\tbitLength=" + v.bitLength() + "\tlowestSetBit=" + v.getLowestSetBit() + "\t" + hex(v.toByteArray()));
}
h("# == binary: and, or, xor, andNot (a, b, results) ==");
BigInteger[] W = { I("0"), I("-1"), I("12"), I("-12"), I("4294967295"), I("-4294967296"), BigInteger.ONE.shiftLeft(100).add(I("12345")), BigInteger.ONE.shiftLeft(100).negate().subtract(BigInteger.ONE) };
for (BigInteger a : W) for (BigInteger b : W) {
  h(a + "\t" + b + "\tand=" + a.and(b) + "\tor=" + a.or(b) + "\txor=" + a.xor(b) + "\tandNot=" + a.andNot(b));
}
h("# == shifts: value, n, shiftLeft(n), shiftRight(n) ==");
int[] N = { -65, -64, -33, -32, -1, 0, 1, 3, 31, 32, 33, 63, 64, 65, 100 };
BigInteger[] S = { I("0"), I("1"), I("-1"), I("5"), I("-5"), I("-256"), I("-2147483648"), I("-18446744073709551616"), BigInteger.ONE.shiftLeft(100).negate().subtract(BigInteger.ONE) };
for (BigInteger v : S) for (int n : N) h(v + "\t" + n + "\tshl=" + v.shiftLeft(n) + "\tshr=" + v.shiftRight(n));
h("# == testBit / setBit / clearBit / flipBit: value, n, results ==");
int[] B = { 0, 1, 3, 7, 31, 32, 63, 64, 100, 200 };
BigInteger[] T = { I("0"), I("5"), I("-5"), I("-256"), I("-2147483648"), BigInteger.ONE.shiftLeft(100).add(I("12345")), BigInteger.ONE.shiftLeft(100).negate().subtract(BigInteger.ONE) };
for (BigInteger v : T) for (int n : B) h(v + "\t" + n + "\ttest=" + v.testBit(n) + "\tset=" + v.setBit(n) + "\tclear=" + v.clearBit(n) + "\tflip=" + v.flipBit(n));
h("# == error cases ==");
p("I(\"5\").testBit(-1)", () -> I("5").testBit(-1));
p("I(\"5\").setBit(-1)", () -> I("5").setBit(-1));
p("I(\"5\").clearBit(-1)", () -> I("5").clearBit(-1));
p("I(\"5\").flipBit(-1)", () -> I("5").flipBit(-1));
p("I(\"5\").testBit(Integer.MAX_VALUE)", () -> I("5").testBit(Integer.MAX_VALUE));
p("I(\"-5\").testBit(Integer.MAX_VALUE)", () -> I("-5").testBit(Integer.MAX_VALUE));
p("I(\"5\").clearBit(Integer.MAX_VALUE)", () -> I("5").clearBit(Integer.MAX_VALUE));
p("I(\"-5\").setBit(Integer.MAX_VALUE)", () -> I("-5").setBit(Integer.MAX_VALUE));
p("I(\"5\").setBit(Integer.MAX_VALUE)", () -> I("5").setBit(Integer.MAX_VALUE));
p("I(\"5\").setBit(Integer.MAX_VALUE - 1).bitLength()", () -> I("5").setBit(Integer.MAX_VALUE - 1).bitLength());
p("I(\"5\").flipBit(Integer.MAX_VALUE)", () -> I("5").flipBit(Integer.MAX_VALUE));
p("I(\"-5\").clearBit(Integer.MAX_VALUE)", () -> I("-5").clearBit(Integer.MAX_VALUE));
p("I(\"-5\").flipBit(Integer.MAX_VALUE)", () -> I("-5").flipBit(Integer.MAX_VALUE));
p("I(\"0\").shiftLeft(Integer.MAX_VALUE)", () -> I("0").shiftLeft(Integer.MAX_VALUE));
p("I(\"0\").shiftRight(Integer.MIN_VALUE)", () -> I("0").shiftRight(Integer.MIN_VALUE));
p("I(\"1\").shiftLeft(Integer.MAX_VALUE)", () -> I("1").shiftLeft(Integer.MAX_VALUE));
p("I(\"1\").shiftLeft(Integer.MAX_VALUE - 1).bitLength()", () -> I("1").shiftLeft(Integer.MAX_VALUE - 1).bitLength());
p("I(\"-1\").shiftLeft(Integer.MAX_VALUE - 1).bitLength()", () -> I("-1").shiftLeft(Integer.MAX_VALUE - 1).bitLength());
p("I(\"-1\").shiftLeft(Integer.MAX_VALUE)", () -> I("-1").shiftLeft(Integer.MAX_VALUE));
p("I(\"1\").shiftRight(Integer.MIN_VALUE)", () -> I("1").shiftRight(Integer.MIN_VALUE));
p("I(\"1\").shiftLeft(Integer.MIN_VALUE)", () -> I("1").shiftLeft(Integer.MIN_VALUE));
p("I(\"-1\").shiftLeft(Integer.MIN_VALUE)", () -> I("-1").shiftLeft(Integer.MIN_VALUE));
p("I(\"-12345\").shiftRight(Integer.MAX_VALUE)", () -> I("-12345").shiftRight(Integer.MAX_VALUE));
p("I(\"12345\").shiftRight(Integer.MAX_VALUE)", () -> I("12345").shiftRight(Integer.MAX_VALUE));
p("I(\"5\").and(null)", () -> I("5").and(null));
p("I(\"5\").add(null)", () -> I("5").add(null));
p("I(\"5\").multiply(null)", () -> I("5").multiply(null));
p("I(\"5\").divide(null)", () -> I("5").divide(null));
p("I(\"5\").gcd(null)", () -> I("5").gcd(null));
p("I(\"5\").mod(null)", () -> I("5").mod(null));
p("I(\"5\").modPow(null, I(\"7\"))", () -> I("5").modPow(null, I("7")));
p("I(\"5\").modPow(I(\"2\"), null)", () -> I("5").modPow(I("2"), null));
p("I(\"5\").equals(\"5\")", () -> I("5").equals("5"));
/exit
