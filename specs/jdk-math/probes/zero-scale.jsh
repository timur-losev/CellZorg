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
h("# == zero results whose ideal scale falls outside the int range ==");
p("D(\"0E-2147483647\").multiply(D(\"0E-1\"))", () -> D("0E-2147483647").multiply(D("0E-1")));
p("D(\"0E-2147483647\").multiply(D(\"1E-1\"))", () -> D("0E-2147483647").multiply(D("1E-1")));
p("D(\"0E+2147483647\").multiply(D(\"1E+5\"))", () -> D("0E+2147483647").multiply(D("1E+5")));
p("D(\"0E-2147483647\").divide(D(\"1E+5\"))", () -> D("0E-2147483647").divide(D("1E+5")));
p("D(\"0E+2147483647\").divide(D(\"1E-5\"))", () -> D("0E+2147483647").divide(D("1E-5")));
p("D(\"0E-2147483647\").divide(D(\"7E+5\"), mc(3))", () -> D("0E-2147483647").divide(D("7E+5"), mc(3)));
p("D(\"0E-1000\").pow(3000000)", () -> D("0E-1000").pow(3000000));
p("D(\"0E+1000\").pow(3000000)", () -> D("0E+1000").pow(3000000));
p("D(\"0E-1000\").pow(3000000, mc(9))", () -> D("0E-1000").pow(3000000, mc(9)));
p("D(\"0E-2147483647\").movePointLeft(5)", () -> D("0E-2147483647").movePointLeft(5));
p("D(\"0E+2147483647\").movePointRight(5)", () -> D("0E+2147483647").movePointRight(5));
p("D(\"0E-2147483647\").scaleByPowerOfTen(-5)", () -> D("0E-2147483647").scaleByPowerOfTen(-5));
p("D(\"0E+2147483647\").scaleByPowerOfTen(5)", () -> D("0E+2147483647").scaleByPowerOfTen(5));
p("D(\"0E-2147483647\").divideToIntegralValue(D(\"1E+5\"))", () -> D("0E-2147483647").divideToIntegralValue(D("1E+5")));
p("D(\"0E-2147483647\").remainder(D(\"1E+5\"))", () -> D("0E-2147483647").remainder(D("1E+5")));
p("D(\"0E-2147483647\").divideToIntegralValue(D(\"1E+5\"), mc(3))", () -> D("0E-2147483647").divideToIntegralValue(D("1E+5"), mc(3)));
p("D(\"0E-2147483647\").stripTrailingZeros()", () -> D("0E-2147483647").stripTrailingZeros());
p("D(\"0E+2147483648\").ulp()", () -> D("0E+2147483648").ulp());
p("D(\"0E-2147483647\").setScale(Integer.MIN_VALUE)", () -> D("0E-2147483647").setScale(Integer.MIN_VALUE));
p("D(\"0E-2147483647\").add(D(\"0E+2147483648\"), mc(3))", () -> D("0E-2147483647").add(D("0E+2147483648"), mc(3)));
p("D(\"0E-2147483647\").add(D(\"1E+2147483647\"), mc(3))", () -> D("0E-2147483647").add(D("1E+2147483647"), mc(3)));
h("# == nonzero results whose scale falls below Integer.MIN_VALUE ==");
p("D(\"1E+1000\").pow(3000000)", () -> D("1E+1000").pow(3000000));
p("D(\"1E+5\").scaleByPowerOfTen(Integer.MAX_VALUE)", () -> D("1E+5").scaleByPowerOfTen(Integer.MAX_VALUE));
p("D(\"1E+5\").movePointLeft(-Integer.MAX_VALUE)", () -> D("1E+5").movePointLeft(-Integer.MAX_VALUE));
p("D(\"1E+2147483647\").multiply(D(\"1E+1\"))", () -> D("1E+2147483647").multiply(D("1E+1")));
p("D(\"1E+2147483648\").multiply(D(\"1E+1\"))", () -> D("1E+2147483648").multiply(D("1E+1")));
p("D(\"1E+2147483648\").multiply(D(\"10\"), mc(1))", () -> D("1E+2147483648").multiply(D("10"), mc(1)));
p("D(\"1E+2147483648\").divide(D(\"0.1\"))", () -> D("1E+2147483648").divide(D("0.1")));
p("D(\"1E+2147483648\").divide(D(\"0.1\"), mc(3))", () -> D("1E+2147483648").divide(D("0.1"), mc(3)));
p("D(\"1E+2147483648\").add(D(\"1E+2147483648\"))", () -> D("1E+2147483648").add(D("1E+2147483648")));
p("D(\"9E+2147483648\").add(D(\"1E+2147483648\"), mc(1))", () -> D("9E+2147483648").add(D("1E+2147483648"), mc(1)));
p("D(\"9E+2147483648\").round(mc(1))", () -> D("9E+2147483648").round(mc(1)));
p("D(\"95E+2147483647\").round(mc(1))", () -> D("95E+2147483647").round(mc(1)));
p("D(\"1E+1000\").pow(3000000, mc(5))", () -> D("1E+1000").pow(3000000, mc(5)));
p("D(\"1E-1000\").pow(3000000, mc(5))", () -> D("1E-1000").pow(3000000, mc(5)));
/exit
