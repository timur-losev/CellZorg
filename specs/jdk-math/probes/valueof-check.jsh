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
// valueOf(double) == new BigDecimal(Double.toString(d)) on random doubles (seed 31337), incl. scale.
Random r = new Random(31337L); int bad = 0;
for (int i = 0; i < 200000; i++) {
  double d = switch (i % 4) { case 0 -> Double.longBitsToDouble(r.nextLong()); case 1 -> r.nextDouble() * Math.pow(10, r.nextInt(40) - 20); case 2 -> (double) r.nextInt(100000) / 1000; default -> (double) (float) (r.nextGaussian() * 1e6); };
  if (Double.isNaN(d) || Double.isInfinite(d)) continue;
  BigDecimal a = BigDecimal.valueOf(d), b = new BigDecimal(Double.toString(d));
  if (!a.equals(b)) { bad++; if (bad < 5) h("MISMATCH " + d); }
}
h("valueOf(double) vs new BigDecimal(Double.toString(d)): mismatches " + bad);
h("# supplementary-plane digits (surrogate pairs) and other exotic digits");
p("I(\"\\uD835\\uDFCE\")", () -> I("\uD835\uDFCE"));
p("D(\"\\uD835\\uDFCE\")", () -> D("\uD835\uDFCE"));
p("D(\"1\\uFF25\\u0033\")", () -> D("1\uFF253"));
p("D(\"\\u0966\\u0967.\\u0968\")", () -> D("\u0966\u0967.\u0968"));
p("I(\"\\u0966\\u0967\\u0968\")", () -> I("\u0966\u0967\u0968"));
p("D(\"1\\u00B7\")", () -> D("1\u00B7"));
p("D(\"\\u2212\" + \"1\")", () -> D("\u22121"));
p("I(\"\\u2212\" + \"1\")", () -> I("\u22121"));
p("D(\"0000000000000000000000001\")", () -> D("0000000000000000000000001"));
p("D(\"-0000000000000000000000000.000\")", () -> D("-0000000000000000000000000.000"));
try { new BigDecimal("\uD835\uDFCE"); } catch (NumberFormatException e) { h("message char at index 10 for the surrogate-pair input: U+" + Integer.toHexString(e.getMessage().charAt(10)).toUpperCase()); }
/exit
