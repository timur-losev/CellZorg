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
// hashCode inference. Hypotheses, stated over observable values only:
//  HI(x): write |x| in base 2^32, most significant word first: w0..wk-1 (zero has no words).
//         h = 0; for each word: h = 31*h + w (32-bit wrapping, w taken as unsigned);
//         result = h * signum(x) (32-bit wrapping).
//  HD(d): 31 * HI(unscaled(d)) + scale(d)  (32-bit wrapping), where d = unscaled * 10^-scale.
static int HI(BigInteger x) {
  BigInteger m = x.abs(); int n = (m.bitLength() + 31) / 32; int h = 0;
  for (int i = n - 1; i >= 0; i--) { int w = m.shiftRight(32 * i).intValue(); h = 31 * h + w; }
  return h * x.signum();
}
static int HD(BigDecimal d) { return 31 * HI(d.unscaledValue()) + d.scale(); }
h("# == BigInteger samples: value, hashCode(), HI ==");
String[] s = { "0", "1", "-1", "2", "31", "-31", "4294967295", "4294967296", "-4294967296", "2147483647", "2147483648", "-2147483648",
  "9223372036854775807", "-9223372036854775808", "18446744073709551616", "123456789012345678901234567890", "-123456789012345678901234567890" };
for (String t : s) { BigInteger x = I(t); h(t + "\t" + x.hashCode() + "\t" + HI(x)); }
h("# == BigDecimal samples: value, scale, hashCode(), HD ==");
String[] u = { "0", "0.0", "0.00", "0E+3", "1", "1.0", "1.00", "-1", "-1.0", "2.0", "2.00", "1E+3", "1000", "123.456", "-123.456",
  "9223372036854775807", "-9223372036854775808", "9223372036854775808", "-9223372036854775809", "92233720368547758.07", "1E-2147483647", "1E+2147483647", "123456789012345678901234567890.123456789" };
for (String t : u) { BigDecimal x = D(t); h(t + "\t" + x.scale() + "\t" + x.hashCode() + "\t" + HD(x)); }
h("# == randomized verification (seed 20261228) ==");
Random r = new Random(20261228L);
int bad = 0, n = 0;
for (int i = 0; i < 20000; i++) {
  BigInteger x = new BigInteger(r.nextInt(300), r); if (r.nextBoolean()) x = x.negate();
  n++; if (x.hashCode() != HI(x)) { bad++; if (bad < 5) h("MISMATCH BI " + x); }
  BigDecimal d = new BigDecimal(x, r.nextInt(41) - 20);
  n++; if (d.hashCode() != HD(d)) { bad++; if (bad < 5) h("MISMATCH BD " + d); }
  long l = r.nextLong() >> r.nextInt(64); BigDecimal e = BigDecimal.valueOf(l, r.nextInt() );
  n++; if (e.hashCode() != HD(e)) { bad++; if (bad < 5) h("MISMATCH BD " + e); }
}
h("checked " + n + " values, mismatches " + bad);
h("# first 20 random samples (value / hashCode) for golden tests");
Random r2 = new Random(7L);
for (int i = 0; i < 20; i++) { BigInteger x = new BigInteger(r2.nextInt(200), r2); if (r2.nextBoolean()) x = x.negate(); BigDecimal d = new BigDecimal(x, r2.nextInt(21) - 10); h(x + "\t" + x.hashCode() + "\t" + d + "\t" + d.hashCode()); }
/exit
