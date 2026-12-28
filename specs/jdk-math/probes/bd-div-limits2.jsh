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
// Overflow threshold of divide(mc) near the scale limit as a function of operand digit counts.
static boolean ok(BigDecimal a, BigDecimal b, MathContext m) { try { a.divide(b, m); return true; } catch (ArithmeticException e) { if (!e.getMessage().equals("Overflow")) h("other: " + e.getMessage()); return false; } }
long[][] pairs = { {1, 3}, {12345, 3}, {1, 12347}, {12345, 12347}, {99999, 3}, {1, 99997}, {123456789, 7} };
for (long[] pq : pairs) for (int p : new int[]{ 1, 3, 10 }) {
  // smallest k such that dividend scale MAX-k (divisor scale 0) succeeds
  int first = -1;
  for (int k = 0; k <= 30; k++) if (ok(BigDecimal.valueOf(pq[0], Integer.MAX_VALUE - k), BigDecimal.valueOf(pq[1]), mc(p))) { first = k; break; }
  int dd = Long.toString(pq[0]).length(), dv = Long.toString(pq[1]).length();
  h("dividend " + pq[0] + " (" + dd + " digits) / divisor " + pq[1] + " (" + dv + " digits), p=" + p + ": succeeds from preferred scale MAX-" + first + "  => fails iff ps + p - (dividendDigits - divisorDigits) [" + (p - (dd - dv)) + "] ... check: p-(dd-dv)=" + (p - (dd - dv)) + " (+1 if dividend digits >= divisor digits? )");
}
/exit
