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
// Randomized golden cases for BigDecimal (seed 19961103). Operands are printed with
// toString() (which round-trips value and scale); results as "toString (scale s)".
// MathContext printed as its toString().
static String run(X x) { try { return fmt(x.run()); } catch (Throwable t) { return "EX " + t.getClass().getName() + ": " + t.getMessage(); } }
static String strs(BigDecimal d) { return d.toString() + " | " + d.toPlainString() + " | " + d.toEngineeringString(); }
Random r = new Random(19961103L);
RoundingMode[] RM = RoundingMode.values();
int[] PREC = { 0, 1, 2, 3, 4, 5, 7, 9, 16, 20, 34 };
static BigDecimal rnd(Random r) {
  BigInteger u = new BigInteger(r.nextInt(r.nextInt(4) == 0 ? 200 : 64), r);
  if (r.nextInt(10) == 0) u = BigInteger.TEN.pow(r.nextInt(8)).multiply(BigInteger.valueOf(r.nextInt(100)));
  if (r.nextBoolean()) u = u.negate();
  return new BigDecimal(u, r.nextInt(r.nextInt(6) == 0 ? 60 : 16) - (r.nextInt(6) == 0 ? 30 : 6));
}
String[] ops = { "add", "subtract", "multiply", "divide", "divide(mc)", "add(mc)", "subtract(mc)", "multiply(mc)", "divideToIntegralValue", "divideToIntegralValue(mc)",
  "remainder", "remainder(mc)", "divideAndRemainder", "divideAndRemainder(mc)", "round", "setScale(rm)", "setScale", "stripTrailingZeros", "strings", "compareTo",
  "equals", "hashCode", "precision", "pow", "pow(mc)", "movePointLeft", "movePointRight", "scaleByPowerOfTen", "ulp", "negate(mc)", "abs(mc)", "plus(mc)",
  "doubleValue", "floatValue", "longValue", "intValue", "toBigInteger", "longValueExact", "intValueExact", "max", "min", "new(String,mc)" };
for (int i = 0; i < 2520; i++) {
  String op = ops[i % ops.length];
  BigDecimal a = rnd(r), b = rnd(r);
  if (r.nextInt(15) == 0) b = new BigDecimal(BigInteger.ZERO, r.nextInt(9) - 4);
  if (op.startsWith("divide") && !op.equals("divide(mc)") && r.nextInt(3) == 0) b = new BigDecimal(BigInteger.valueOf(r.nextInt(2000) - 1000), r.nextInt(9) - 4);
  if (op.equals("divide") && r.nextBoolean()) { BigInteger q = BigInteger.ONE.shiftLeft(r.nextInt(12)).multiply(BigInteger.valueOf(5).pow(r.nextInt(8))); if (r.nextBoolean()) q = q.negate(); b = new BigDecimal(q, r.nextInt(9) - 4); }
  MathContext mc = new MathContext(PREC[r.nextInt(PREC.length)], RM[r.nextInt(r.nextInt(5) == 0 ? 8 : 7)]);
  int n = r.nextInt(40) - 10;
  final BigDecimal A = a, B = b; final MathContext MC = mc; final int N = n;
  String args, res;
  switch (op) {
    case "add": args = a + "\t" + b; res = run(() -> A.add(B)); break;
    case "subtract": args = a + "\t" + b; res = run(() -> A.subtract(B)); break;
    case "multiply": args = a + "\t" + b; res = run(() -> A.multiply(B)); break;
    case "divide": args = a + "\t" + b; res = run(() -> A.divide(B)); break;
    case "divide(mc)": args = a + "\t" + b + "\t" + mc; res = run(() -> A.divide(B, MC)); break;
    case "add(mc)": args = a + "\t" + b + "\t" + mc; res = run(() -> A.add(B, MC)); break;
    case "subtract(mc)": args = a + "\t" + b + "\t" + mc; res = run(() -> A.subtract(B, MC)); break;
    case "multiply(mc)": args = a + "\t" + b + "\t" + mc; res = run(() -> A.multiply(B, MC)); break;
    case "divideToIntegralValue": args = a + "\t" + b; res = run(() -> A.divideToIntegralValue(B)); break;
    case "divideToIntegralValue(mc)": args = a + "\t" + b + "\t" + mc; res = run(() -> A.divideToIntegralValue(B, MC)); break;
    case "remainder": args = a + "\t" + b; res = run(() -> A.remainder(B)); break;
    case "remainder(mc)": args = a + "\t" + b + "\t" + mc; res = run(() -> A.remainder(B, MC)); break;
    case "divideAndRemainder": args = a + "\t" + b; res = run(() -> A.divideAndRemainder(B)); break;
    case "divideAndRemainder(mc)": args = a + "\t" + b + "\t" + mc; res = run(() -> A.divideAndRemainder(B, MC)); break;
    case "round": args = a + "\t" + mc; res = run(() -> A.round(MC)); break;
    case "setScale(rm)": { int s = r.nextInt(30) - 10; RoundingMode m = RM[r.nextInt(8)]; args = a + "\t" + s + "\t" + m; res = run(() -> A.setScale(s, m)); break; }
    case "setScale": { int s = a.scale() + r.nextInt(9) - 4; args = a + "\t" + s; res = run(() -> A.setScale(s)); break; }
    case "stripTrailingZeros": args = "" + a; res = run(() -> A.stripTrailingZeros()); break;
    case "strings": args = "" + a; res = run(() -> strs(A)); break;
    case "compareTo": args = a + "\t" + b; res = run(() -> A.compareTo(B)); break;
    case "equals": { BigDecimal c = r.nextBoolean() ? b : a.setScale(a.scale() + r.nextInt(3)); args = a + "\t" + c; res = run(() -> A.equals(c)); break; }
    case "hashCode": args = "" + a; res = run(() -> A.hashCode()); break;
    case "precision": args = "" + a; res = run(() -> A.precision()); break;
    case "pow": { int e = r.nextInt(25) - 2; args = a + "\t" + e; res = run(() -> A.pow(e)); break; }
    case "pow(mc)": { int e = r.nextInt(60) - 20; args = a + "\t" + e + "\t" + mc; res = run(() -> A.pow(e, MC)); break; }
    case "movePointLeft": args = a + "\t" + n; res = run(() -> A.movePointLeft(N)); break;
    case "movePointRight": args = a + "\t" + n; res = run(() -> A.movePointRight(N)); break;
    case "scaleByPowerOfTen": args = a + "\t" + n; res = run(() -> A.scaleByPowerOfTen(N)); break;
    case "ulp": args = "" + a; res = run(() -> A.ulp()); break;
    case "negate(mc)": args = a + "\t" + mc; res = run(() -> A.negate(MC)); break;
    case "abs(mc)": args = a + "\t" + mc; res = run(() -> A.abs(MC)); break;
    case "plus(mc)": args = a + "\t" + mc; res = run(() -> A.plus(MC)); break;
    case "doubleValue": args = "" + a; res = run(() -> A.doubleValue()); break;
    case "floatValue": args = "" + a; res = run(() -> A.floatValue()); break;
    case "longValue": args = "" + a; res = run(() -> A.longValue()); break;
    case "intValue": args = "" + a; res = run(() -> A.intValue()); break;
    case "toBigInteger": args = "" + a; res = run(() -> A.toBigInteger()); break;
    case "longValueExact": args = "" + a; res = run(() -> A.longValueExact()); break;
    case "intValueExact": args = "" + a; res = run(() -> A.intValueExact()); break;
    case "max": args = a + "\t" + b; res = run(() -> A.max(B)); break;
    case "min": args = a + "\t" + b; res = run(() -> A.min(B)); break;
    default: { String s = a.toPlainString(); args = s + "\t" + mc; res = run(() -> new BigDecimal(s, MC)); break; }
  }
  h(op + "\t" + args + "\t=> " + res);
}
/exit
