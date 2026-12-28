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
// Model check: the scale/rounding rules written in specs/jdk-math/bigdecimal.md, implemented
// independently with integer arithmetic on (unscaled, scale) pairs, compared with the JDK on
// random inputs (seed 4242). Prints the number of agreements/disagreements per operation.
record V(BigInteger u, int s) {}
static V v(BigDecimal d) { return new V(d.unscaledValue(), d.scale()); }
static BigDecimal bd(V x) { return new BigDecimal(x.u(), x.s()); }
static BigInteger TEN_ = BigInteger.TEN;
static BigInteger p10(long n) { return TEN_.pow((int) n); }
static int digits(BigInteger u) { return u.signum() == 0 ? 1 : u.abs().toString().length(); }
static V strip(V x) { if (x.u().signum() == 0) return x; BigInteger u = x.u(); long s = x.s(); while (true) { BigInteger[] qr = u.divideAndRemainder(TEN_); if (qr[1].signum() != 0) break; u = qr[0]; s--; } return new V(u, (int) s); }
static V atScale(V x, long s) { if (s < x.s()) throw new IllegalStateException(); return new V(x.u().multiply(p10(s - x.s())), (int) s); }
static BigInteger roundDiv(BigInteger num, BigInteger den, RoundingMode m) {
  BigInteger[] qr = num.divideAndRemainder(den); BigInteger q = qr[0], r = qr[1];
  if (r.signum() == 0) return q;
  int sign = num.signum() * den.signum(); BigInteger inc = BigInteger.valueOf(sign);
  int cmp = r.abs().shiftLeft(1).compareTo(den.abs());
  switch (m) {
    case UP: return q.add(inc);
    case DOWN: return q;
    case CEILING: return sign > 0 ? q.add(inc) : q;
    case FLOOR: return sign < 0 ? q.add(inc) : q;
    case HALF_UP: return cmp >= 0 ? q.add(inc) : q;
    case HALF_DOWN: return cmp > 0 ? q.add(inc) : q;
    case HALF_EVEN: return (cmp > 0 || (cmp == 0 && q.testBit(0))) ? q.add(inc) : q;
    default: throw new ArithmeticException("Rounding necessary");
  }
}
// round a nonzero exact value to p digits (p > 0); result keeps exactly p digits
static V roundP(V x, int p, RoundingMode m) {
  int d = digits(x.u()); if (d <= p) return x;
  int drop = d - p; BigInteger q = roundDiv(x.u(), p10(drop), m); long s = (long) x.s() - drop;
  if (digits(q) > p) { q = q.divide(TEN_); s--; }
  return new V(q, (int) s);
}
// R1: result of an operation whose exact value is x and whose preferred scale is ps
static V r1(V x, long ps, MathContext mc) {
  int p = mc.getPrecision();
  if (x.u().signum() == 0) return new V(BigInteger.ZERO, (int) ps);
  V st = strip(x); int d = digits(st.u());
  if (p == 0) return atScale(st, Math.max(ps, st.s()));
  if (d <= p) { long lo = st.s(), hi = (long) st.s() + p - d; return atScale(st, Math.max(lo, Math.min(ps, hi))); }
  return roundP(st, p, mc.getRoundingMode());
}
static V add(V a, V b) { int s = Math.max(a.s(), b.s()); return new V(atScale(a, s).u().add(atScale(b, s).u()), s); }
static V neg(V a) { return new V(a.u().negate(), a.s()); }
static V mul(V a, V b) { return new V(a.u().multiply(b.u()), a.s() + b.s()); }
// exact quotient if terminating, else null
static V exactQuot(V a, V b) {
  BigInteger g = a.u().gcd(b.u()); BigInteger den = b.u().divide(g); BigInteger num = a.u().divide(g);
  if (den.signum() < 0) { den = den.negate(); num = num.negate(); }
  int k = 0; BigInteger d2 = den; while (!d2.testBit(0) && d2.signum() != 0) { d2 = d2.shiftRight(1); k++; }
  int j = 0; while (d2.mod(BigInteger.valueOf(5)).signum() == 0) { d2 = d2.divide(BigInteger.valueOf(5)); j++; }
  if (!d2.equals(BigInteger.ONE)) return null;
  int e = Math.max(k, j); BigInteger u = num.multiply(p10(e)).divide(den);
  return strip(new V(u, a.s() - b.s() + e));
}
// quotient rounded to p digits for a non-terminating quotient
static V roundQuot(V a, V b, int p, RoundingMode m) {
  // choose k so that trunc(|a.u*10^k / b.u|) has exactly p digits (or p+1 then adjust)
  long est = (long) p - (digits(a.u()) - digits(b.u())) + 1; int k = (int) est;
  while (true) {
    BigInteger num = k >= 0 ? a.u().multiply(p10(k)) : a.u(); BigInteger den = k >= 0 ? b.u() : b.u().multiply(p10(-k));
    BigInteger t = num.divide(den); int dt = t.signum() == 0 ? 0 : digits(t);
    if (dt > p) { k--; continue; } if (dt < p) { k++; continue; }
    BigInteger q = roundDiv(num, den, m); long s = (long) a.s() - b.s() + k;
    if (digits(q) > p) { q = q.divide(TEN_); s--; }
    return new V(q, (int) s);
  }
}
static V divideMc(V a, V b, MathContext mc) {
  if (b.u().signum() == 0) throw new ArithmeticException(a.u().signum() == 0 ? "Division undefined" : "Division by zero");
  long ps = (long) a.s() - b.s();
  if (a.u().signum() == 0) return new V(BigInteger.ZERO, (int) ps);
  V e = exactQuot(a, b);
  if (e != null) return r1(e, ps, mc);
  if (mc.getPrecision() == 0) throw new ArithmeticException("Non-terminating decimal expansion; no exact representable decimal result.");
  return roundQuot(a, b, mc.getPrecision(), mc.getRoundingMode());
}
static V dtiv(V a, V b, MathContext mc) {
  if (b.u().signum() == 0) throw new ArithmeticException(a.u().signum() == 0 ? "Division undefined" : "Division by zero");
  long ps = (long) a.s() - b.s();
  // integer part of a/b
  long sh = (long) a.s() - b.s(); BigInteger num = a.u(), den = b.u();
  if (sh > 0) den = den.multiply(p10(sh)); else num = num.multiply(p10(-sh));
  BigInteger q = num.divide(den);
  int p = mc.getPrecision();
  if (q.signum() == 0) return new V(BigInteger.ZERO, (int) ps);
  V st = strip(new V(q, 0)); int d = digits(st.u());
  if (p > 0 && d > p) throw new ArithmeticException("Division impossible");
  long hi = p == 0 ? Long.MAX_VALUE : (long) st.s() + p - d;
  return atScale(st, Math.max(st.s(), Math.min(ps, hi)));
}
static String show(X x) { try { Object o = x.run(); if (o instanceof V vv) return fmt(bd(vv)); if (o instanceof V[] a) return "[" + fmt(bd(a[0])) + ", " + fmt(bd(a[1])) + "]"; return fmt(o); } catch (Throwable t) { return "EX " + t.getMessage(); } }
Random r = new Random(4242L);
RoundingMode[] RM = RoundingMode.values();
int[] PREC = { 0, 1, 2, 3, 4, 5, 7, 9, 16, 34 };
static BigDecimal rnd(Random r) {
  BigInteger u = new BigInteger(r.nextInt(r.nextInt(4) == 0 ? 160 : 50), r);
  if (r.nextInt(6) == 0) u = TEN_.pow(r.nextInt(8)).multiply(BigInteger.valueOf(r.nextInt(100)));
  if (r.nextBoolean()) u = u.negate();
  return new BigDecimal(u, r.nextInt(25) - 10);
}
Map<String, int[]> stats = new TreeMap<>(); List<String> bad = new ArrayList<>();
for (int i = 0; i < 60000; i++) {
  BigDecimal a = rnd(r), b = rnd(r);
  if (r.nextInt(4) == 0) b = new BigDecimal(BigInteger.valueOf(r.nextInt(400) - 200), r.nextInt(9) - 4);
  if (r.nextInt(5) == 0) { BigInteger q = BigInteger.ONE.shiftLeft(r.nextInt(10)).multiply(BigInteger.valueOf(5).pow(r.nextInt(6))); b = new BigDecimal(r.nextBoolean() ? q : q.negate(), r.nextInt(9) - 4); }
  MathContext mc = new MathContext(PREC[r.nextInt(PREC.length)], RM[r.nextInt(r.nextInt(5) == 0 ? 8 : 7)]);
  V A = v(a), B = v(b); final BigDecimal fa = a, fb = b; final MathContext fm = mc;
  int sc = r.nextInt(30) - 10; RoundingMode sm = RM[r.nextInt(8)];
  String[][] cases = {
    { "add", show(() -> fa.add(fb)), show(() -> add(A, B)) },
    { "subtract", show(() -> fa.subtract(fb)), show(() -> add(A, neg(B))) },
    { "multiply", show(() -> fa.multiply(fb)), show(() -> mul(A, B)) },
    { "add(mc)", show(() -> fa.add(fb, fm)), show(() -> r1(add(A, B), Math.max(A.s(), B.s()), fm)) },
    { "subtract(mc)", show(() -> fa.subtract(fb, fm)), show(() -> r1(add(A, neg(B)), Math.max(A.s(), B.s()), fm)) },
    { "multiply(mc)", show(() -> fa.multiply(fb, fm)), show(() -> r1(mul(A, B), (long) A.s() + B.s(), fm)) },
    { "divide", show(() -> fa.divide(fb)), show(() -> divideMc(A, B, MathContext.UNLIMITED)) },
    { "divide(mc)", show(() -> fa.divide(fb, fm)), show(() -> divideMc(A, B, fm)) },
    { "round", show(() -> fa.round(fm)), show(() -> r1(A, A.s(), fm)) },
    { "negate(mc)", show(() -> fa.negate(fm)), show(() -> r1(neg(A), A.s(), fm)) },
    { "divideToIntegralValue", show(() -> fa.divideToIntegralValue(fb)), show(() -> dtiv(A, B, MathContext.UNLIMITED)) },
    { "divideToIntegralValue(mc)", show(() -> fa.divideToIntegralValue(fb, fm)), show(() -> dtiv(A, B, fm)) },
    { "remainder", show(() -> fa.remainder(fb)), show(() -> add(A, neg(mul(dtiv(A, B, MathContext.UNLIMITED), B)))) },
    { "remainder(mc)", show(() -> fa.remainder(fb, fm)), show(() -> add(A, neg(mul(dtiv(A, B, fm), B)))) },
    { "divideAndRemainder(mc)", show(() -> fa.divideAndRemainder(fb, fm)), show(() -> { V q = dtiv(A, B, fm); return new V[]{ q, add(A, neg(mul(q, B))) }; }) },
    { "setScale(rm)", show(() -> fa.setScale(sc, sm)), show(() -> sc >= A.s() ? atScale(A, sc) : new V(roundDiv(A.u(), p10((long) A.s() - sc), sm), sc)) },
  };
  for (String[] c : cases) {
    int[] st = stats.computeIfAbsent(c[0], k -> new int[2]);
    if (c[1].equals(c[2])) st[0]++; else { st[1]++; if (bad.size() < 40) bad.add(c[0] + "\t" + a + "\t" + b + "\t" + mc + "\tjdk=" + c[1] + "\tmodel=" + c[2]); }
  }
}
for (var e : stats.entrySet()) h(e.getKey() + "\tagree=" + e.getValue()[0] + "\tdisagree=" + e.getValue()[1]);
for (String s : bad) h("DISAGREE\t" + s);
/exit
