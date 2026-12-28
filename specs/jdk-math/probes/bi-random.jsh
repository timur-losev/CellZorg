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
// Randomized golden cases for BigInteger (seed 20261228). One line per case:
// op <TAB> operands (decimal) <TAB> result (or EX class: message).
static String run(X x) { try { return fmt(x.run()); } catch (Throwable t) { return "EX " + t.getClass().getName() + ": " + t.getMessage(); } }
Random r = new Random(20261228L);
static BigInteger rnd(Random r, int maxBits) { BigInteger v = new BigInteger(r.nextInt(maxBits + 1), r); return r.nextBoolean() ? v.negate() : v; }
String[] ops = { "add", "subtract", "multiply", "divide", "remainder", "mod", "divideAndRemainder", "gcd", "pow", "modPow", "modInverse",
  "and", "or", "xor", "andNot", "not", "shiftLeft", "shiftRight", "bitCount", "bitLength", "getLowestSetBit", "testBit", "setBit", "clearBit", "flipBit",
  "toByteArray", "toString(radix)", "hashCode", "intValue", "longValue", "doubleValue", "floatValue", "compareTo", "signum", "abs", "negate", "min", "max" };
for (int i = 0; i < 1600; i++) {
  String op = ops[i % ops.length];
  BigInteger a = rnd(r, 1 + r.nextInt(r.nextInt(3) == 0 ? 300 : 70));
  BigInteger b = rnd(r, 1 + r.nextInt(r.nextInt(3) == 0 ? 300 : 70));
  if (r.nextInt(12) == 0) b = BigInteger.ZERO;
  int n = r.nextInt(5) == 0 ? r.nextInt(400) - 200 : r.nextInt(70) - 5;
  BigInteger m = rnd(r, 1 + r.nextInt(100)); if (r.nextInt(8) != 0) m = m.abs();
  final BigInteger A = a, B = b, M = m; final int N = n;
  String args, res;
  switch (op) {
    case "add": args = a + "\t" + b; res = run(() -> A.add(B)); break;
    case "subtract": args = a + "\t" + b; res = run(() -> A.subtract(B)); break;
    case "multiply": args = a + "\t" + b; res = run(() -> A.multiply(B)); break;
    case "divide": args = a + "\t" + b; res = run(() -> A.divide(B)); break;
    case "remainder": args = a + "\t" + b; res = run(() -> A.remainder(B)); break;
    case "mod": args = a + "\t" + m; res = run(() -> A.mod(M)); break;
    case "divideAndRemainder": args = a + "\t" + b; res = run(() -> A.divideAndRemainder(B)); break;
    case "gcd": args = a + "\t" + b; res = run(() -> A.gcd(B)); break;
    case "pow": { int e = r.nextInt(40) - 2; args = a + "\t" + e; res = run(() -> A.pow(e)); break; }
    case "modPow": args = a + "\t" + b + "\t" + m; res = run(() -> A.modPow(B, M)); break;
    case "modInverse": args = a + "\t" + m; res = run(() -> A.modInverse(M)); break;
    case "and": args = a + "\t" + b; res = run(() -> A.and(B)); break;
    case "or": args = a + "\t" + b; res = run(() -> A.or(B)); break;
    case "xor": args = a + "\t" + b; res = run(() -> A.xor(B)); break;
    case "andNot": args = a + "\t" + b; res = run(() -> A.andNot(B)); break;
    case "not": args = "" + a; res = run(() -> A.not()); break;
    case "shiftLeft": args = a + "\t" + n; res = run(() -> A.shiftLeft(N)); break;
    case "shiftRight": args = a + "\t" + n; res = run(() -> A.shiftRight(N)); break;
    case "bitCount": args = "" + a; res = run(() -> A.bitCount()); break;
    case "bitLength": args = "" + a; res = run(() -> A.bitLength()); break;
    case "getLowestSetBit": args = "" + a; res = run(() -> A.getLowestSetBit()); break;
    case "testBit": args = a + "\t" + n; res = run(() -> A.testBit(N)); break;
    case "setBit": args = a + "\t" + n; res = run(() -> A.setBit(N)); break;
    case "clearBit": args = a + "\t" + n; res = run(() -> A.clearBit(N)); break;
    case "flipBit": args = a + "\t" + n; res = run(() -> A.flipBit(N)); break;
    case "toByteArray": args = "" + a; res = run(() -> A.toByteArray()); break;
    case "toString(radix)": { int rx = r.nextInt(40) - 1; args = a + "\t" + rx; res = run(() -> A.toString(rx)); break; }
    case "hashCode": args = "" + a; res = run(() -> A.hashCode()); break;
    case "intValue": args = "" + a; res = run(() -> A.intValue()); break;
    case "longValue": args = "" + a; res = run(() -> A.longValue()); break;
    case "doubleValue": args = "" + a; res = run(() -> A.doubleValue()); break;
    case "floatValue": args = "" + a; res = run(() -> A.floatValue()); break;
    case "compareTo": args = a + "\t" + b; res = run(() -> A.compareTo(B)); break;
    case "signum": args = "" + a; res = run(() -> A.signum()); break;
    case "abs": args = "" + a; res = run(() -> A.abs()); break;
    case "negate": args = "" + a; res = run(() -> A.negate()); break;
    case "min": args = a + "\t" + b; res = run(() -> A.min(B)); break;
    default: args = a + "\t" + b; res = run(() -> A.max(B)); break;
  }
  h(op + "\t" + args + "\t=> " + res);
}
/exit
