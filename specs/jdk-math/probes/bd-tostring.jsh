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
// toString / toPlainString / toEngineeringString over an [unscaled, scale] grid.
long[] U = { 0, 1, -1, 7, 12, 123, -123, 1234, 12345, 123456, 1000, -10 };
int[] SC = { -10, -7, -6, -5, -4, -3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 12 };
h("# unscaled\tscale\ttoString\ttoPlainString\ttoEngineeringString");
for (long u : U) for (int s : SC) { BigDecimal d = BigDecimal.valueOf(u, s); h(u + "\t" + s + "\t" + d + "\t" + d.toPlainString() + "\t" + d.toEngineeringString()); }
h("# extreme scales (toString, toEngineeringString)");
for (long u : new long[]{ 0, 1, -12, 123 }) for (int s : new int[]{ Integer.MIN_VALUE, Integer.MIN_VALUE + 1, -2147483647 + 5, 2147483647, 2147483646, 2147483645 }) { BigDecimal d = BigDecimal.valueOf(u, s); h(u + "\t" + s + "\t" + d + "\t" + d.toEngineeringString()); }
h("# engineering-notation zeros with every scale residue");
for (int s = -12; s <= 12; s++) { BigDecimal d = BigDecimal.valueOf(0, s); h("0\t" + s + "\t" + d + "\t" + d.toEngineeringString() + "\t" + new BigDecimal(d.toEngineeringString()).scale()); }
h("# large unscaled values");
BigInteger big = new BigInteger("123456789012345678901234567890");
for (int s : new int[]{ -5, 0, 5, 29, 30, 35, 36, 37 }) { BigDecimal d = new BigDecimal(big.negate(), s); h(d.toString() + "\t" + d.toPlainString() + "\t" + d.toEngineeringString()); }
h("# toPlainString with large negative scale (length)");
p("BigDecimal.valueOf(1, -100000).toPlainString().length()", () -> BigDecimal.valueOf(1, -100000).toPlainString().length());
p("BigDecimal.valueOf(-1, 100000).toPlainString().length()", () -> BigDecimal.valueOf(-1, 100000).toPlainString().length());
p("BigDecimal.valueOf(1, -2147483647).toPlainString().length()", () -> BigDecimal.valueOf(1, -2147483647).toPlainString().length());
p("BigDecimal.valueOf(1, 2147483647).toPlainString().length()", () -> BigDecimal.valueOf(1, 2147483647).toPlainString().length());
p("BigDecimal.valueOf(0, 2147483647).toPlainString().length()", () -> BigDecimal.valueOf(0, 2147483647).toPlainString().length());
p("BigDecimal.valueOf(0, -2147483647).toPlainString()", () -> BigDecimal.valueOf(0, -2147483647).toPlainString());
p("BigDecimal.valueOf(0, -5).toPlainString()", () -> BigDecimal.valueOf(0, -5).toPlainString());
p("BigDecimal.valueOf(1, -1000000000).toPlainString().length()", () -> BigDecimal.valueOf(1, -1000000000).toPlainString().length());
p("BigDecimal.valueOf(1, -1100000000).toPlainString().length()", () -> BigDecimal.valueOf(1, -1100000000).toPlainString().length());
/exit
