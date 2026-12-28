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
// Rounding-mode tables: setScale(0, mode) and round(new MathContext(p, mode)).
RoundingMode[] RM = RoundingMode.values();
StringBuilder hd = new StringBuilder("# value");
for (RoundingMode m : RM) hd.append('\t').append(m);
h("# == setScale(0, mode) ==");
h(hd.toString());
String[] vals = { "5.5", "2.5", "1.6", "1.1", "1.0", "-1.0", "-1.1", "-1.6", "-2.5", "-5.5", "0.5", "-0.5", "0.4999999999999999999", "0.5000000000000000001", "-0.5000000000000000001", "0.0", "0.01", "-0.01", "9.5", "-9.5", "9.4", "99.5", "123456789012345678901234567890.5", "-123456789012345678901234567890.5", "3.50", "3.51", "3.49", "4.50", "4.500000000000000000000000000000000001" };
for (String v : vals) { StringBuilder sb = new StringBuilder(v); for (RoundingMode m : RM) { String r; try { r = D(v).setScale(0, m).toString(); } catch (ArithmeticException e) { r = "EX:" + e.getMessage(); } sb.append('\t').append(r); } h(sb.toString()); }
h("# == round(new MathContext(2, mode)) ==");
h(hd.toString());
String[] vals2 = { "1.25", "1.35", "-1.25", "-1.35", "1.251", "-1.249", "125", "135", "-125", "1250", "0.0125", "9.95", "-9.95", "9.94", "99.5", "0.000000", "1.2", "12", "120", "1.20000000000000000000001", "1.24999999999999999999999" };
for (String v : vals2) { StringBuilder sb = new StringBuilder(v); for (RoundingMode m : RM) { String r; try { r = D(v).round(new MathContext(2, m)).toString(); } catch (ArithmeticException e) { r = "EX:" + e.getMessage(); } sb.append('\t').append(r); } h(sb.toString()); }
h("# == standard contexts on 2/3, 1/7, -1/3 and 10^40/3 ==");
for (String[] q : new String[][]{ {"2","3"}, {"1","7"}, {"-1","3"}, {"1E+40","3"}, {"5","2"} }) {
  for (MathContext c : new MathContext[]{ MathContext.DECIMAL32, MathContext.DECIMAL64, MathContext.DECIMAL128 }) {
    h(q[0] + "/" + q[1] + "\t" + c + "\t" + fmt(D(q[0]).divide(D(q[1]), c)));
  }
}
p("D(\"1\").divide(D(\"3\"), MathContext.UNLIMITED)", () -> D("1").divide(D("3"), MathContext.UNLIMITED));
p("D(\"1\").divide(D(\"8\"), MathContext.UNLIMITED)", () -> D("1").divide(D("8"), MathContext.UNLIMITED));
p("D(\"0.1\").add(D(\"0.2\"), MathContext.DECIMAL32)", () -> D("0.1").add(D("0.2"), MathContext.DECIMAL32));
p("D(\"12345678.5\").round(MathContext.DECIMAL32)", () -> D("12345678.5").round(MathContext.DECIMAL32));
p("D(\"12345675.5\").round(MathContext.DECIMAL32)", () -> D("12345675.5").round(MathContext.DECIMAL32));
p("D(\"12345665\").round(MathContext.DECIMAL32)", () -> D("12345665").round(MathContext.DECIMAL32));
p("D(\"12345675\").round(MathContext.DECIMAL32)", () -> D("12345675").round(MathContext.DECIMAL32));
/exit
