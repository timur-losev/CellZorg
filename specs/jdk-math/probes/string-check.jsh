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
// Model check of the string-form rules in bigdecimal.md §string forms (seed 99).
static String sci(BigInteger u, int s, boolean eng) {
  String c = u.abs().toString(); int len = c.length(); long adj = -(long) s + (len - 1);
  StringBuilder b = new StringBuilder(); if (u.signum() < 0) b.append('-');
  if (s >= 0 && adj >= -6) {
    if (s == 0) b.append(c);
    else if (len > s) b.append(c, 0, len - s).append('.').append(c, len - s, len);
    else { b.append("0."); for (int i = 0; i < s - len; i++) b.append('0'); b.append(c); }
    return b.toString();
  }
  long e;
  if (!eng) { b.append(c.charAt(0)); if (len > 1) b.append('.').append(c, 1, len); e = adj; }
  else if (u.signum() == 0) { long m = Math.floorMod(adj, 3); if (m == 0) { b.append('0'); e = adj; } else if (m == 1) { b.append("0.00"); e = adj + 2; } else { b.append("0.0"); e = adj + 1; } }
  else { int sig = (int) Math.floorMod(adj, 3); e = adj - sig; int ip = sig + 1; if (len > ip) b.append(c, 0, ip).append('.').append(c, ip, len); else { b.append(c); for (int i = len; i < ip; i++) b.append('0'); } }
  if (e != 0 || !eng) b.append('E').append(e >= 0 ? "+" : "").append(e);
  return b.toString();
}
static String plain(BigInteger u, int s) {
  String c = u.abs().toString(); StringBuilder b = new StringBuilder(); if (u.signum() < 0) b.append('-');
  if (s <= 0) { b.append(c); if (u.signum() != 0) for (int i = 0; i < -s; i++) b.append('0'); return b.toString(); }
  int len = c.length(); if (len > s) b.append(c, 0, len - s).append('.').append(c, len - s, len); else { b.append("0."); for (int i = 0; i < s - len; i++) b.append('0'); b.append(c); }
  return b.toString();
}
Random r = new Random(99L); int bad = 0, n = 0;
for (int i = 0; i < 300000; i++) {
  BigInteger u = new BigInteger(r.nextInt(r.nextInt(3) == 0 ? 120 : 30), r); if (r.nextInt(8) == 0) u = BigInteger.ZERO; if (r.nextBoolean()) u = u.negate();
  int s = r.nextInt(10) == 0 ? (r.nextBoolean() ? Integer.MAX_VALUE - r.nextInt(5) : Integer.MIN_VALUE + r.nextInt(5)) : r.nextInt(60) - 30;
  BigDecimal d = new BigDecimal(u, s); n++;
  boolean ok = d.toString().equals(sci(u, s, false)) && d.toEngineeringString().equals(sci(u, s, true));
  if (s > -40 && s < 40) ok &= d.toPlainString().equals(plain(u, s));
  if (!ok) { bad++; if (bad < 10) h("MISMATCH " + u + " " + s + " " + d + " " + d.toEngineeringString() + " " + sci(u, s, true) + " " + d.toPlainString()); }
}
h("checked " + n + " values (toString, toEngineeringString, toPlainString), mismatches " + bad);
/exit
