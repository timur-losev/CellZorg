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
// Hypothesis check for pow(int, MathContext) with precision > 0 (ANSI X3.274 as the Javadoc
// describes it): working context = (p + elength + 1 digits, same rounding mode); scan the bits
// of |n| from the most significant one-bit down; square the accumulator between bits; multiply
// by x for each one-bit; for n < 0 divide ONE by the accumulator in the working context;
// finally round to mc. Compare with the JDK on random inputs, and with exact-then-round.
static BigDecimal sim(BigDecimal x, int n, MathContext mc) {
  int p = mc.getPrecision();
  if (n < -999999999 || n > 999999999) throw new ArithmeticException("Invalid operation");
  if (n == 0) return BigDecimal.ONE;
  int mag = Math.abs(n);
  int elength = Integer.toString(mag).length();
  if (elength > p) throw new ArithmeticException("Invalid operation");
  MathContext work = new MathContext(p + elength + 1, mc.getRoundingMode());
  BigDecimal acc = BigDecimal.ONE;
  String bits = Integer.toBinaryString(mag);
  for (int i = 0; i < bits.length(); i++) {
    if (i > 0) acc = acc.multiply(acc, work);
    if (bits.charAt(i) == '1') acc = acc.multiply(x, work);
  }
  if (n < 0) acc = BigDecimal.ONE.divide(acc, work);
  return acc.round(mc);
}
static String run(X x) { try { return fmt(x.run()); } catch (Throwable t) { return "EX " + t.getClass().getSimpleName() + ": " + t.getMessage(); } }
Random r = new Random(5150L);
int same = 0, diff = 0, notCorrectlyRounded = 0, total = 0;
RoundingMode[] RM = RoundingMode.values();
List<String> diffs = new ArrayList<>(); List<String> ncr = new ArrayList<>();
for (int i = 0; i < 4000; i++) {
  BigInteger u = new BigInteger(1 + r.nextInt(40), r); if (r.nextBoolean()) u = u.negate();
  BigDecimal x = new BigDecimal(u, r.nextInt(13) - 6);
  int n = r.nextInt(5) == 0 ? r.nextInt(2001) - 1000 : r.nextInt(41) - 20;
  MathContext mc = new MathContext(1 + r.nextInt(r.nextBoolean() ? 6 : 40), RM[r.nextInt(r.nextInt(4) == 0 ? 8 : 7)]);
  final BigDecimal fx = x; final int fn = n; final MathContext fm = mc;
  String jdk = run(() -> fx.pow(fn, fm));
  String hyp = run(() -> sim(fx, fn, fm));
  total++;
  if (jdk.equals(hyp)) same++; else { diff++; if (diffs.size() < 30) diffs.add(x + "\t" + n + "\t" + mc + "\tjdk=" + jdk + "\thyp=" + hyp); }
  if (n >= 0 && n <= 300 && !jdk.startsWith("EX")) {
    String exact = run(() -> fx.pow(fn).round(fm));
    if (!exact.equals(jdk)) { notCorrectlyRounded++; if (ncr.size() < 20) ncr.add(x + "\t" + n + "\t" + mc + "\tjdk=" + jdk + "\texactThenRound=" + exact); }
  }
}
h("total " + total + " same " + same + " diff " + diff + " (jdk pow(n,mc) != pow(n).round(mc) for n in 0..300: " + notCorrectlyRounded + ")");
for (String s : diffs) h("DIFF\t" + s);
for (String s : ncr) h("NOT-CORRECTLY-ROUNDED\t" + s);
/exit
