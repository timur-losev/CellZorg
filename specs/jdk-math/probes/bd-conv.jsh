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
h("# == valueOf(double): equals new BigDecimal(Double.toString(d)) ==");
p("BigDecimal.valueOf(0.1)", () -> BigDecimal.valueOf(0.1));
p("BigDecimal.valueOf(0.0)", () -> BigDecimal.valueOf(0.0));
p("BigDecimal.valueOf(-0.0)", () -> BigDecimal.valueOf(-0.0));
p("BigDecimal.valueOf(1.0)", () -> BigDecimal.valueOf(1.0));
p("BigDecimal.valueOf(1)", () -> BigDecimal.valueOf(1));
p("BigDecimal.valueOf(100.0)", () -> BigDecimal.valueOf(100.0));
p("BigDecimal.valueOf(123.456)", () -> BigDecimal.valueOf(123.456));
p("BigDecimal.valueOf(-123.456)", () -> BigDecimal.valueOf(-123.456));
p("BigDecimal.valueOf(1e-3)", () -> BigDecimal.valueOf(1e-3));
p("BigDecimal.valueOf(1e-4)", () -> BigDecimal.valueOf(1e-4));
p("BigDecimal.valueOf(0.001234)", () -> BigDecimal.valueOf(0.001234));
p("BigDecimal.valueOf(1e6)", () -> BigDecimal.valueOf(1e6));
p("BigDecimal.valueOf(1e7)", () -> BigDecimal.valueOf(1e7));
p("BigDecimal.valueOf(1.5e7)", () -> BigDecimal.valueOf(1.5e7));
p("BigDecimal.valueOf(12345678.9)", () -> BigDecimal.valueOf(12345678.9));
p("BigDecimal.valueOf(1e21)", () -> BigDecimal.valueOf(1e21));
p("BigDecimal.valueOf(1e22)", () -> BigDecimal.valueOf(1e22));
p("BigDecimal.valueOf(1e23)", () -> BigDecimal.valueOf(1e23));
p("BigDecimal.valueOf(2e-323)", () -> BigDecimal.valueOf(2e-323));
p("BigDecimal.valueOf(Double.MIN_VALUE)", () -> BigDecimal.valueOf(Double.MIN_VALUE));
p("BigDecimal.valueOf(Double.MAX_VALUE)", () -> BigDecimal.valueOf(Double.MAX_VALUE));
p("BigDecimal.valueOf(Double.MIN_NORMAL)", () -> BigDecimal.valueOf(Double.MIN_NORMAL));
p("BigDecimal.valueOf(9007199254740993.0)", () -> BigDecimal.valueOf(9007199254740993.0));
p("BigDecimal.valueOf(0.30000000000000004)", () -> BigDecimal.valueOf(0.30000000000000004));
p("BigDecimal.valueOf(1.0/3)", () -> BigDecimal.valueOf(1.0/3));
p("BigDecimal.valueOf(2.0/3)", () -> BigDecimal.valueOf(2.0/3));
p("BigDecimal.valueOf((double) 0.1f)", () -> BigDecimal.valueOf((double) 0.1f));
p("BigDecimal.valueOf(1.0E-5)", () -> BigDecimal.valueOf(1.0E-5));
p("BigDecimal.valueOf(5e-324)", () -> BigDecimal.valueOf(5e-324));
p("BigDecimal.valueOf(Double.NaN)", () -> BigDecimal.valueOf(Double.NaN));
p("BigDecimal.valueOf(Double.POSITIVE_INFINITY)", () -> BigDecimal.valueOf(Double.POSITIVE_INFINITY));
p("BigDecimal.valueOf(Double.NEGATIVE_INFINITY)", () -> BigDecimal.valueOf(Double.NEGATIVE_INFINITY));
h("# == BigDecimal Number conversions ==");
p("D(\"1.99\").intValue()", () -> D("1.99").intValue());
p("D(\"-1.99\").intValue()", () -> D("-1.99").intValue());
p("D(\"1E+10\").intValue()", () -> D("1E+10").intValue());
p("D(\"4294967297.9\").intValue()", () -> D("4294967297.9").intValue());
p("D(\"-4294967297.9\").longValue()", () -> D("-4294967297.9").longValue());
p("D(\"18446744073709551617\").longValue()", () -> D("18446744073709551617").longValue());
p("D(\"1E+20\").longValue()", () -> D("1E+20").longValue());
p("D(\"1E+2147483647\").intValue()", () -> D("1E+2147483647").intValue());
p("D(\"1E-2147483647\").intValue()", () -> D("1E-2147483647").intValue());
p("D(\"300.7\").byteValue()", () -> D("300.7").byteValue());
p("D(\"-129.5\").byteValue()", () -> D("-129.5").byteValue());
p("D(\"65537.5\").shortValue()", () -> D("65537.5").shortValue());
p("D(\"0.1\").doubleValue()", () -> D("0.1").doubleValue());
p("D(\"0.1\").floatValue()", () -> D("0.1").floatValue());
p("D(\"1E+400\").doubleValue()", () -> D("1E+400").doubleValue());
p("D(\"-1E+400\").doubleValue()", () -> D("-1E+400").doubleValue());
p("D(\"1E-400\").doubleValue()", () -> D("1E-400").doubleValue());
p("D(\"-1E-400\").doubleValue()", () -> D("-1E-400").doubleValue());
p("D(\"1E-50\").floatValue()", () -> D("1E-50").floatValue());
p("D(\"-1E-50\").floatValue()", () -> D("-1E-50").floatValue());
p("D(\"4.9E-324\").doubleValue()", () -> D("4.9E-324").doubleValue());
p("D(\"2.4703282292062327E-324\").doubleValue()", () -> D("2.4703282292062327E-324").doubleValue());
p("D(\"2.4703282292062328E-324\").doubleValue()", () -> D("2.4703282292062328E-324").doubleValue());
p("D(\"1.7976931348623157E+308\").doubleValue()", () -> D("1.7976931348623157E+308").doubleValue());
p("D(\"1.797693134862315799999E+308\").doubleValue()", () -> D("1.797693134862315799999E+308").doubleValue());
p("D(\"1.7976931348623158E+308\").doubleValue()", () -> D("1.7976931348623158E+308").doubleValue());
p("D(\"9007199254740993\").doubleValue()", () -> D("9007199254740993").doubleValue());
p("D(\"9007199254740993.000000000000000000001\").doubleValue()", () -> D("9007199254740993.000000000000000000001").doubleValue());
p("D(\"0.30000000000000004\").doubleValue()", () -> D("0.30000000000000004").doubleValue());
p("D(\"123456789.123456789\").doubleValue()", () -> D("123456789.123456789").doubleValue());
p("D(\"123456789.123456789\").floatValue()", () -> D("123456789.123456789").floatValue());
p("D(\"16777217\").floatValue()", () -> D("16777217").floatValue());
p("D(\"16777217.0000000001\").floatValue()", () -> D("16777217.0000000001").floatValue());
p("D(\"3.4028235E+38\").floatValue()", () -> D("3.4028235E+38").floatValue());
p("D(\"3.4028236E+38\").floatValue()", () -> D("3.4028236E+38").floatValue());
p("D(\"1.4E-45\").floatValue()", () -> D("1.4E-45").floatValue());
p("D(\"7E-46\").floatValue()", () -> D("7E-46").floatValue());
p("D(\"7.1E-46\").floatValue()", () -> D("7.1E-46").floatValue());
p("D(\"0.000\").doubleValue()", () -> D("0.000").doubleValue());
p("D(\"-0.000\").doubleValue()", () -> D("-0.000").doubleValue());
p("D(\"1E+2147483647\").doubleValue()", () -> D("1E+2147483647").doubleValue());
p("D(\"1E-2147483647\").doubleValue()", () -> D("1E-2147483647").doubleValue());
p("D(\"-1E-2147483647\").doubleValue()", () -> D("-1E-2147483647").doubleValue());
h("# == exact narrowing ==");
p("D(\"127\").byteValueExact()", () -> D("127").byteValueExact());
p("D(\"127.0\").byteValueExact()", () -> D("127.0").byteValueExact());
p("D(\"128\").byteValueExact()", () -> D("128").byteValueExact());
p("D(\"1.5\").byteValueExact()", () -> D("1.5").byteValueExact());
p("D(\"-128.000\").byteValueExact()", () -> D("-128.000").byteValueExact());
p("D(\"-129\").byteValueExact()", () -> D("-129").byteValueExact());
p("D(\"32767\").shortValueExact()", () -> D("32767").shortValueExact());
p("D(\"32768\").shortValueExact()", () -> D("32768").shortValueExact());
p("D(\"0.5\").shortValueExact()", () -> D("0.5").shortValueExact());
p("D(\"2147483647\").intValueExact()", () -> D("2147483647").intValueExact());
p("D(\"2147483648\").intValueExact()", () -> D("2147483648").intValueExact());
p("D(\"2147483647.5\").intValueExact()", () -> D("2147483647.5").intValueExact());
p("D(\"21474836470E-1\").intValueExact()", () -> D("21474836470E-1").intValueExact());
p("D(\"1E+9\").intValueExact()", () -> D("1E+9").intValueExact());
p("D(\"1E+10\").intValueExact()", () -> D("1E+10").intValueExact());
p("D(\"1E+2147483647\").intValueExact()", () -> D("1E+2147483647").intValueExact());
p("D(\"1E-2147483647\").intValueExact()", () -> D("1E-2147483647").intValueExact());
p("D(\"0E-2147483647\").intValueExact()", () -> D("0E-2147483647").intValueExact());
p("D(\"0E+2147483647\").intValueExact()", () -> D("0E+2147483647").intValueExact());
p("D(\"9223372036854775807\").longValueExact()", () -> D("9223372036854775807").longValueExact());
p("D(\"9223372036854775808\").longValueExact()", () -> D("9223372036854775808").longValueExact());
p("D(\"-9223372036854775808\").longValueExact()", () -> D("-9223372036854775808").longValueExact());
p("D(\"-9223372036854775809\").longValueExact()", () -> D("-9223372036854775809").longValueExact());
p("D(\"9223372036854775807.1\").longValueExact()", () -> D("9223372036854775807.1").longValueExact());
p("D(\"4294967296\").intValueExact()", () -> D("4294967296").intValueExact());
p("D(\"18446744073709551616\").longValueExact()", () -> D("18446744073709551616").longValueExact());
p("D(\"18446744073709551616\").intValueExact()", () -> D("18446744073709551616").intValueExact());
p("D(\"1E+19\").longValueExact()", () -> D("1E+19").longValueExact());
p("D(\"1E+100\").longValueExact()", () -> D("1E+100").longValueExact());
p("D(\"1.0E+1\").longValueExact()", () -> D("1.0E+1").longValueExact());
p("D(\"123.000\").longValueExact()", () -> D("123.000").longValueExact());
p("D(\"123.001\").longValueExact()", () -> D("123.001").longValueExact());
h("# == toBigInteger / toBigIntegerExact ==");
p("D(\"123.99\").toBigInteger()", () -> D("123.99").toBigInteger());
p("D(\"-123.99\").toBigInteger()", () -> D("-123.99").toBigInteger());
p("D(\"1E+30\").toBigInteger()", () -> D("1E+30").toBigInteger());
p("D(\"1E-30\").toBigInteger()", () -> D("1E-30").toBigInteger());
p("D(\"-1E-30\").toBigInteger()", () -> D("-1E-30").toBigInteger());
p("D(\"123.000\").toBigIntegerExact()", () -> D("123.000").toBigIntegerExact());
p("D(\"123.001\").toBigIntegerExact()", () -> D("123.001").toBigIntegerExact());
p("D(\"1E+3\").toBigIntegerExact()", () -> D("1E+3").toBigIntegerExact());
p("D(\"1E-2147483647\").toBigInteger()", () -> D("1E-2147483647").toBigInteger());
p("D(\"1E-2147483647\").toBigIntegerExact()", () -> D("1E-2147483647").toBigIntegerExact());
p("D(\"0E-2147483647\").toBigIntegerExact()", () -> D("0E-2147483647").toBigIntegerExact());
p("D(\"1E+2147483647\").toBigInteger()", () -> D("1E+2147483647").toBigInteger());
/exit
