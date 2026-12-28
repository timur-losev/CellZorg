// Probe prelude: helpers only. Exercises the public java.net API, prints results.
import java.net.*;
import java.util.*;
interface X { Object run() throws Throwable; }
static String hex(byte[] b) { if (b == null) return "null"; StringBuilder sb = new StringBuilder("bytes" + b.length + "["); for (int i = 0; i < b.length; i++) { if (i > 0) sb.append(' '); sb.append(String.format("%02x", b[i] & 0xff)); } return sb.append(']').toString(); }
static String desc(InetAddress a) { return a.getClass().getSimpleName() + " " + a + " " + hex(a.getAddress()); }
static String fmt(Object o) {
  if (o == null) return "null";
  if (o instanceof InetAddress a) return desc(a);
  if (o instanceof InetAddress[] a) { StringBuilder sb = new StringBuilder("[" + a.length + "] "); for (int i = 0; i < a.length; i++) { if (i > 0) sb.append(" | "); sb.append(desc(a[i])); } return sb.toString(); }
  if (o instanceof byte[] b) return hex(b);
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
static String b(boolean x) { return x ? "T" : "-"; }
static InetAddress A(String s) throws Exception { return InetAddress.getByName(s); }
