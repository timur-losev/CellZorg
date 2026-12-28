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
h("# == MathContext constants and constructors ==");
p("MathContext.UNLIMITED.toString()", () -> MathContext.UNLIMITED.toString());
p("MathContext.DECIMAL32.toString()", () -> MathContext.DECIMAL32.toString());
p("MathContext.DECIMAL64.toString()", () -> MathContext.DECIMAL64.toString());
p("MathContext.DECIMAL128.toString()", () -> MathContext.DECIMAL128.toString());
p("MathContext.DECIMAL32.getPrecision()", () -> MathContext.DECIMAL32.getPrecision());
p("MathContext.DECIMAL32.getRoundingMode()", () -> MathContext.DECIMAL32.getRoundingMode());
p("MathContext.UNLIMITED.getRoundingMode()", () -> MathContext.UNLIMITED.getRoundingMode());
p("new MathContext(5).toString()", () -> new MathContext(5).toString());
p("new MathContext(0).toString()", () -> new MathContext(0).toString());
p("new MathContext(5, FLOOR).toString()", () -> new MathContext(5, FLOOR).toString());
p("new MathContext(Integer.MAX_VALUE, UNNECESSARY).toString()", () -> new MathContext(Integer.MAX_VALUE, UNNECESSARY).toString());
p("new MathContext(-1)", () -> new MathContext(-1));
p("new MathContext(-1, FLOOR)", () -> new MathContext(-1, FLOOR));
p("new MathContext(Integer.MIN_VALUE)", () -> new MathContext(Integer.MIN_VALUE));
p("new MathContext(5, null)", () -> new MathContext(5, null));
p("new MathContext(-1, null)", () -> new MathContext(-1, null));
h("# == MathContext equality ==");
p("new MathContext(7, HALF_EVEN).equals(MathContext.DECIMAL32)", () -> new MathContext(7, HALF_EVEN).equals(MathContext.DECIMAL32));
p("new MathContext(7, HALF_EVEN) == MathContext.DECIMAL32", () -> new MathContext(7, HALF_EVEN) == MathContext.DECIMAL32);
p("new MathContext(7).equals(MathContext.DECIMAL32)", () -> new MathContext(7).equals(MathContext.DECIMAL32));
p("new MathContext(0, HALF_UP).equals(MathContext.UNLIMITED)", () -> new MathContext(0, HALF_UP).equals(MathContext.UNLIMITED));
p("new MathContext(0, HALF_EVEN).equals(MathContext.UNLIMITED)", () -> new MathContext(0, HALF_EVEN).equals(MathContext.UNLIMITED));
p("new MathContext(7).equals(null)", () -> new MathContext(7).equals(null));
p("new MathContext(7).equals(\"precision=7 roundingMode=HALF_UP\")", () -> new MathContext(7).equals("precision=7 roundingMode=HALF_UP"));
p("new MathContext(7).hashCode() == new MathContext(7).hashCode()", () -> new MathContext(7).hashCode() == new MathContext(7).hashCode());
p("new MathContext(7).hashCode() - HALF_UP.hashCode()", () -> new MathContext(7).hashCode() - HALF_UP.hashCode());
p("new MathContext(8).hashCode() - HALF_UP.hashCode()", () -> new MathContext(8).hashCode() - HALF_UP.hashCode());
p("new MathContext(1000, DOWN).hashCode() - DOWN.hashCode()", () -> new MathContext(1000, DOWN).hashCode() - DOWN.hashCode());
p("new MathContext(Integer.MAX_VALUE, DOWN).hashCode() - DOWN.hashCode()", () -> new MathContext(Integer.MAX_VALUE, DOWN).hashCode() - DOWN.hashCode());
p("new MathContext(0, CEILING).hashCode() - CEILING.hashCode()", () -> new MathContext(0, CEILING).hashCode() - CEILING.hashCode());
p("HALF_UP.hashCode() == System.identityHashCode(HALF_UP)", () -> HALF_UP.hashCode() == System.identityHashCode(HALF_UP));
h("# == precision huge: behaviour with operations ==");
p("D(\"1\").divide(D(\"3\"), new MathContext(Integer.MAX_VALUE))", () -> D("1").divide(D("3"), new MathContext(Integer.MAX_VALUE)));
p("D(\"2\").divide(D(\"4\"), new MathContext(Integer.MAX_VALUE))", () -> D("2").divide(D("4"), new MathContext(Integer.MAX_VALUE)));
p("D(\"123.456\").round(new MathContext(Integer.MAX_VALUE))", () -> D("123.456").round(new MathContext(Integer.MAX_VALUE)));
p("D(\"123.456\").add(D(\"1\"), new MathContext(Integer.MAX_VALUE))", () -> D("123.456").add(D("1"), new MathContext(Integer.MAX_VALUE)));
p("D(\"1.5\").pow(3, new MathContext(Integer.MAX_VALUE))", () -> D("1.5").pow(3, new MathContext(Integer.MAX_VALUE)));
p("D(\"1.5\").pow(3, new MathContext(Integer.MAX_VALUE - 1))", () -> D("1.5").pow(3, new MathContext(Integer.MAX_VALUE - 1)));
p("D(\"1.5\").pow(3, new MathContext(999999999))", () -> D("1.5").pow(3, new MathContext(999999999)));
p("D(\"1.5\").pow(3, new MathContext(999999998))", () -> D("1.5").pow(3, new MathContext(999999998)));
p("D(\"1.5\").pow(-3, new MathContext(999999998))", () -> D("1.5").pow(-3, new MathContext(999999998)));
h("# == RoundingMode ==");
p("Arrays.toString(RoundingMode.values())", () -> Arrays.toString(RoundingMode.values()));
p("RoundingMode.values() == RoundingMode.values()", () -> RoundingMode.values() == RoundingMode.values());
p("UP.ordinal()", () -> UP.ordinal());
p("DOWN.ordinal()", () -> DOWN.ordinal());
p("CEILING.ordinal()", () -> CEILING.ordinal());
p("FLOOR.ordinal()", () -> FLOOR.ordinal());
p("HALF_UP.ordinal()", () -> HALF_UP.ordinal());
p("HALF_DOWN.ordinal()", () -> HALF_DOWN.ordinal());
p("HALF_EVEN.ordinal()", () -> HALF_EVEN.ordinal());
p("UNNECESSARY.ordinal()", () -> UNNECESSARY.ordinal());
p("HALF_EVEN.name()", () -> HALF_EVEN.name());
p("HALF_EVEN.toString()", () -> HALF_EVEN.toString());
p("UP.compareTo(UNNECESSARY)", () -> UP.compareTo(UNNECESSARY));
p("UNNECESSARY.compareTo(UP)", () -> UNNECESSARY.compareTo(UP));
p("FLOOR.compareTo(FLOOR)", () -> FLOOR.compareTo(FLOOR));
p("HALF_UP.compareTo(DOWN)", () -> HALF_UP.compareTo(DOWN));
p("HALF_UP.equals(HALF_UP)", () -> HALF_UP.equals(HALF_UP));
p("HALF_UP.equals(\"HALF_UP\")", () -> HALF_UP.equals("HALF_UP"));
p("RoundingMode.valueOf(\"HALF_UP\")", () -> RoundingMode.valueOf("HALF_UP"));
p("RoundingMode.valueOf(\"UNNECESSARY\")", () -> RoundingMode.valueOf("UNNECESSARY"));
p("RoundingMode.valueOf(\"half_up\")", () -> RoundingMode.valueOf("half_up"));
p("RoundingMode.valueOf(\" HALF_UP\")", () -> RoundingMode.valueOf(" HALF_UP"));
p("RoundingMode.valueOf(\"HALF_UP \")", () -> RoundingMode.valueOf("HALF_UP "));
p("RoundingMode.valueOf(\"\")", () -> RoundingMode.valueOf(""));
p("RoundingMode.valueOf(\"ROUND_HALF_UP\")", () -> RoundingMode.valueOf("ROUND_HALF_UP"));
p("RoundingMode.valueOf((String) null)", () -> RoundingMode.valueOf((String) null));
p("HALF_UP.compareTo(null)", () -> HALF_UP.compareTo(null));
/exit
