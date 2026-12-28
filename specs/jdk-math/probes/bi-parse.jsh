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
h("# == BigInteger(String) grammar ==");
p("I(\"0\")", () -> I("0"));
p("I(\"-0\")", () -> I("-0"));
p("I(\"+0\")", () -> I("+0"));
p("I(\"000123\")", () -> I("000123"));
p("I(\"-000123\")", () -> I("-000123"));
p("I(\"+123\")", () -> I("+123"));
p("I(\"123456789012345678901234567890\")", () -> I("123456789012345678901234567890"));
p("I(\"-123456789012345678901234567890\")", () -> I("-123456789012345678901234567890"));
p("I(\"\")", () -> I(""));
p("I(\"+\")", () -> I("+"));
p("I(\"-\")", () -> I("-"));
p("I(\"+-1\")", () -> I("+-1"));
p("I(\"-+1\")", () -> I("-+1"));
p("I(\"--1\")", () -> I("--1"));
p("I(\"++1\")", () -> I("++1"));
p("I(\"1-\")", () -> I("1-"));
p("I(\"1+\")", () -> I("1+"));
p("I(\"1-2\")", () -> I("1-2"));
p("I(\"12+3\")", () -> I("12+3"));
p("I(\" 1\")", () -> I(" 1"));
p("I(\"1 \")", () -> I("1 "));
p("I(\"1_000\")", () -> I("1_000"));
p("I(\"1,000\")", () -> I("1,000"));
p("I(\"1.0\")", () -> I("1.0"));
p("I(\"1e3\")", () -> I("1e3"));
p("I(\"0x10\")", () -> I("0x10"));
p("I(\"\\u0663\\u0664\")", () -> I("\u0663\u0664"));
p("I(\"\\uff11\\uff12\")", () -> I("\uff11\uff12"));
p("I(\"\\u0661\\u0662\\u0663\\u0664\\u0665\\u0666\\u0667\\u0668\\u0669\\u0660\\u0661\\u0662\")", () -> I("\u0661\u0662\u0663\u0664\u0665\u0666\u0667\u0668\u0669\u0660\u0661\u0662"));
p("I(\"-\\u0663\")", () -> I("-\u0663"));
p("I(\"abc\")", () -> I("abc"));
p("I(\"1a\")", () -> I("1a"));
p("I(\"\\u00b2\")", () -> I("\u00b2"));
p("I(\"\\u2163\")", () -> I("\u2163"));
p("I(\"12345678901234567890x\")", () -> I("12345678901234567890x"));
p("I(\"x12345678901234567890\")", () -> I("x12345678901234567890"));
p("I(\"1234567890123456789012345678901234567890-\")", () -> I("1234567890123456789012345678901234567890-"));
p("I(\"1234567890123456789-012345678901234567890\")", () -> I("1234567890123456789-012345678901234567890"));
p("I(null)", () -> I(null));
h("# == BigInteger(String,int) ==");
p("I(\"ff\", 16)", () -> I("ff", 16));
p("I(\"FF\", 16)", () -> I("FF", 16));
p("I(\"-ff\", 16)", () -> I("-ff", 16));
p("I(\"+Ff\", 16)", () -> I("+Ff", 16));
p("I(\"zz\", 36)", () -> I("zz", 36));
p("I(\"ZZ\", 36)", () -> I("ZZ", 36));
p("I(\"-zZ\", 36)", () -> I("-zZ", 36));
p("I(\"101\", 2)", () -> I("101", 2));
p("I(\"102\", 2)", () -> I("102", 2));
p("I(\"10\", 1)", () -> I("10", 1));
p("I(\"10\", 0)", () -> I("10", 0));
p("I(\"10\", -1)", () -> I("10", -1));
p("I(\"10\", 37)", () -> I("10", 37));
p("I(\"\", 1)", () -> I("", 1));
p("I(\"\", 37)", () -> I("", 37));
p("I(\"\", 16)", () -> I("", 16));
p("I(\"-\", 16)", () -> I("-", 16));
p("I(\"+\", 37)", () -> I("+", 37));
p("I(\"g\", 16)", () -> I("g", 16));
p("I(\"7fffffffffffffffffffffffffff\", 16)", () -> I("7fffffffffffffffffffffffffff", 16));
p("I(\"\\uff21\", 16)", () -> I("\uff21", 16));
p("I(\"\\uff41\", 16)", () -> I("\uff41", 16));
p("I(\"\\u0663\", 16)", () -> I("\u0663", 16));
p("I(\"00000000000000000000000000000000000000001\", 2)", () -> I("00000000000000000000000000000000000000001", 2));
p("I(\"-0\", 36)", () -> I("-0", 36));
p("I(null, 1)", () -> I(null, 1));
p("I(null, 10)", () -> I(null, 10));
h("# == valueOf(long) ==");
p("BigInteger.valueOf(0)", () -> BigInteger.valueOf(0));
p("BigInteger.valueOf(-1)", () -> BigInteger.valueOf(-1));
p("BigInteger.valueOf(Long.MAX_VALUE)", () -> BigInteger.valueOf(Long.MAX_VALUE));
p("BigInteger.valueOf(Long.MIN_VALUE)", () -> BigInteger.valueOf(Long.MIN_VALUE));
p("BigInteger.valueOf(16) == BigInteger.valueOf(16)", () -> BigInteger.valueOf(16) == BigInteger.valueOf(16));
p("BigInteger.valueOf(17) == BigInteger.valueOf(17)", () -> BigInteger.valueOf(17) == BigInteger.valueOf(17));
p("BigInteger.valueOf(-16) == BigInteger.valueOf(-16)", () -> BigInteger.valueOf(-16) == BigInteger.valueOf(-16));
p("BigInteger.valueOf(-17) == BigInteger.valueOf(-17)", () -> BigInteger.valueOf(-17) == BigInteger.valueOf(-17));
p("BigInteger.valueOf(10) == BigInteger.TEN", () -> BigInteger.valueOf(10) == BigInteger.TEN);
p("BigInteger.ZERO", () -> BigInteger.ZERO);
p("BigInteger.ONE", () -> BigInteger.ONE);
p("BigInteger.TEN", () -> BigInteger.TEN);
h("# == toString / toString(radix) ==");
p("I(\"255\").toString()", () -> I("255").toString());
p("I(\"-255\").toString()", () -> I("-255").toString());
p("I(\"0\").toString(2)", () -> I("0").toString(2));
p("I(\"255\").toString(2)", () -> I("255").toString(2));
p("I(\"-255\").toString(2)", () -> I("-255").toString(2));
p("I(\"255\").toString(16)", () -> I("255").toString(16));
p("I(\"-255\").toString(16)", () -> I("-255").toString(16));
p("I(\"35\").toString(36)", () -> I("35").toString(36));
p("I(\"-1295\").toString(36)", () -> I("-1295").toString(36));
p("I(\"255\").toString(1)", () -> I("255").toString(1));
p("I(\"255\").toString(0)", () -> I("255").toString(0));
p("I(\"255\").toString(-16)", () -> I("255").toString(-16));
p("I(\"255\").toString(37)", () -> I("255").toString(37));
p("I(\"255\").toString(Integer.MIN_VALUE)", () -> I("255").toString(Integer.MIN_VALUE));
p("I(\"-255\").toString(37)", () -> I("-255").toString(37));
p("I(\"123456789012345678901234567890\").toString(36)", () -> I("123456789012345678901234567890").toString(36));
p("I(\"123456789012345678901234567890\").toString(7)", () -> I("123456789012345678901234567890").toString(7));
p("I(\"-123456789012345678901234567890\").toString(3)", () -> I("-123456789012345678901234567890").toString(3));
p("I(\"123456789012345678901234567890\").toString(16)", () -> I("123456789012345678901234567890").toString(16));
p("BigInteger.TEN.pow(100).toString(36)", () -> BigInteger.TEN.pow(100).toString(36));
p("BigInteger.ONE.shiftLeft(200).subtract(BigInteger.ONE).toString(32)", () -> BigInteger.ONE.shiftLeft(200).subtract(BigInteger.ONE).toString(32));
p("BigInteger.ONE.shiftLeft(200).negate().toString(8)", () -> BigInteger.ONE.shiftLeft(200).negate().toString(8));
/exit
