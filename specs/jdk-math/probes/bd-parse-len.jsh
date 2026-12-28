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
// BigDecimal(String) error-message dependence on input length.
static String m(String s) { try { return "OK " + new BigDecimal(s); } catch (Exception e) { String x = String.valueOf(e.getMessage()); if (x.startsWith("Character array is missing")) return "MISSING_E"; if (x.startsWith("Character ") && x.endsWith("exponential mark.")) return "CHAR[" + x.charAt(10) + "]"; return x; } }
String[] pre = { "", "-", "+", "0.", ".", "-0.", "00000", "1.", "-1." };
String[] suf = { "x", "-", "+", ".x", "E", "Ex", "..", " " };
for (String pr : pre) for (String sf : suf) {
  StringBuilder sb = new StringBuilder("prefix '" + pr + "' suffix '" + sf + "':");
  for (int n = 14; n <= 21; n++) sb.append(" n" + n + "(len" + (pr.length() + n + sf.length()) + ")=" + m(pr + "1".repeat(n) + sf));
  h(sb.toString());
}
h("# invalid char in the middle of a long string");
h(m("1".repeat(10) + "x" + "1".repeat(10)));
h(m("1".repeat(10) + "-" + "1".repeat(10)));
h(m("x" + "1".repeat(30)));
h(m("1".repeat(10) + "." + "1".repeat(10) + "x"));
h(m("1".repeat(25) + "e5x"));
h(m("12345678901234567x"));
h(m("1234567890123456.x"));
h(m("123456789012345.6x"));
h(m("1.23456789012345678x"));
h("# exponent digit counts");
for (String body : new String[]{ "1", "1".repeat(30) }) {
  for (String e : new String[]{ "2147483647", "2147483648", "9999999999", "99999999999", "10000000000", "00000000002147483647", "-00000000002147483647", "0000000000000000000000000000", "1000000000000000000", "-99999999999", "+00000000000000000000000000001" })
    h(body.length() + "-digit body, E" + e + " -> " + m(body + "E" + e));
}
/exit
