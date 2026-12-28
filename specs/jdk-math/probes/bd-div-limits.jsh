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
// Where do representable quotients near the scale limit start to fail?
static String run(X x) { try { return fmt(x.run()); } catch (Throwable t) { return "EX " + t.getMessage(); } }
for (int k = 0; k <= 12; k++) {
  int s = Integer.MAX_VALUE - k;
  final BigDecimal d = BigDecimal.valueOf(1, -s);   // 1E+s
  h("1 / 1E+" + s + "\texact=" + run(() -> BigDecimal.ONE.divide(d)) + "\tmc(1)=" + run(() -> BigDecimal.ONE.divide(d, mc(1))) + "\tmc(3)=" + run(() -> BigDecimal.ONE.divide(d, mc(3))) + "\tmc(10)=" + run(() -> BigDecimal.ONE.divide(d, mc(10))));
}
for (int k = 0; k <= 12; k++) {
  int s = Integer.MAX_VALUE - k;
  final BigDecimal n = BigDecimal.valueOf(1, s);   // 1E-s
  h("1E-" + s + " / 3\tmc(1)=" + run(() -> n.divide(BigDecimal.valueOf(3), mc(1))) + "\tmc(3)=" + run(() -> n.divide(BigDecimal.valueOf(3), mc(3))) + "\t/2 exact=" + run(() -> n.divide(BigDecimal.valueOf(2))) + "\t/2 mc(3)=" + run(() -> n.divide(BigDecimal.valueOf(2), mc(3))));
}
/exit
