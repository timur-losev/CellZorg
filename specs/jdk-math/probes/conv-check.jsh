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
// Number-conversion hypotheses on random values (seed 77):
//  doubleValue() == Double.parseDouble(toString()), floatValue() == Float.parseFloat(toString())
//  (i.e. correctly rounded, ties to even, overflow to +-Infinity, underflow to signed zero);
//  intValue()/longValue() of BigDecimal == low 32/64 bits of the integer part truncated toward zero.
Random r = new Random(77L);
int n = 0, bad = 0;
for (int i = 0; i < 200000; i++) {
  BigInteger u = new BigInteger(r.nextInt(r.nextInt(5) == 0 ? 1200 : 120), r); if (r.nextBoolean()) u = u.negate();
  BigDecimal d = new BigDecimal(u, r.nextInt(r.nextInt(4) == 0 ? 1400 : 80) - (r.nextInt(4) == 0 ? 700 : 40));
  n++;
  if (Double.compare(d.doubleValue(), Double.parseDouble(d.toString())) != 0) { bad++; if (bad < 5) h("BD double " + d); }
  if (Float.compare(d.floatValue(), Float.parseFloat(d.toString())) != 0) { bad++; if (bad < 5) h("BD float " + d); }
  if (Double.compare(u.doubleValue(), Double.parseDouble(u.toString())) != 0) { bad++; if (bad < 5) h("BI double " + u); }
  if (Float.compare(u.floatValue(), Float.parseFloat(u.toString())) != 0) { bad++; if (bad < 5) h("BI float " + u); }
  if (d.scale() > -100 && d.scale() < 300) {
    BigInteger t = d.setScale(0, RoundingMode.DOWN).unscaledValue();
    if (d.intValue() != t.intValue() || d.longValue() != t.longValue()) { bad++; if (bad < 5) h("BD int/long " + d); }
  }
}
h("checked " + n + " random values x 4-5 conversions, mismatches " + bad);
/exit
