/open prelude.jsh
// Hypothesis HB(bytes), stated over getAddress() only:
//   4 bytes: h = big-endian int of the 4 bytes (byte i unsigned, shifted by 8*(3-i)).
//   16 bytes: split into four groups of 4 bytes; for each group c = 0; for each byte b (SIGNED, -128..127): c = c*256 + b (32-bit wrapping);
//             h = sum of the four c (32-bit wrapping).
static int HB(byte[] a) {
  if (a.length == 4) return ((a[0] & 0xff) << 24) | ((a[1] & 0xff) << 16) | ((a[2] & 0xff) << 8) | (a[3] & 0xff);
  int h = 0;
  for (int g = 0; g < 4; g++) { int c = 0; for (int j = 0; j < 4; j++) c = c * 256 + a[4 * g + j]; h += c; }
  return h;
}
// Alternative hypothesis HU: same as HB but bytes unsigned (for contrast).
static int HU(byte[] a) {
  if (a.length == 4) return HB(a);
  int h = 0;
  for (int g = 0; g < 4; g++) { int c = 0; for (int j = 0; j < 4; j++) c = c * 256 + (a[4 * g + j] & 0xff); h += c; }
  return h;
}
h("# literal\tclass\ttoString\tbytes\thashCode\tHB\tHU\thex(hashCode)");
String[] s = { "127.0.0.1", "::1", "0.0.0.0", "::", "10.0.0.1", "192.168.1.10", "172.16.0.5", "169.254.3.4", "255.255.255.255",
  "fe80::1", "fe80::1%1", "fe80::1%2", "fe80::1%99", "2001:db8::ff00:42:8329", "::ffff:1.2.3.4", "1.2.3.4", "::ffff:127.0.0.1", "::1.2.3.4",
  "ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff", "8000::", "::80", "::8080", "::80:0", "::ff", "::7f:ff", "fc00::1", "fec0::1", "ff02::1", "224.0.0.1", "127.0.0.2", "128.0.0.0", "1.1.1.1" };
for (String t : s) {
  try { InetAddress a = A(t); byte[] b = a.getAddress();
    h(t + "\t" + a.getClass().getSimpleName() + "\t" + a + "\t" + hex(b) + "\t" + a.hashCode() + "\t" + HB(b) + "\t" + HU(b) + "\t" + Integer.toHexString(a.hashCode()));
  } catch (Exception e) { h(t + "\tEX " + e); }
}
h("# == scope via Inet6Address.getByAddress(host, bytes, scopeId) ==");
byte[] ll = A("fe80::1").getAddress();
p("getByAddress(null, fe80::1, 0).hashCode()", () -> Inet6Address.getByAddress(null, ll, 0).hashCode());
p("getByAddress(null, fe80::1, 5).hashCode()", () -> Inet6Address.getByAddress(null, ll, 5).hashCode());
p("getByAddress(null, fe80::1, 5)", () -> Inet6Address.getByAddress(null, ll, 5));
p("getByAddress(null, fe80::1, 5).getScopeId()", () -> ((Inet6Address) Inet6Address.getByAddress(null, ll, 5)).getScopeId());
p("getByAddress(\"x\", fe80::1, 5).hashCode()", () -> Inet6Address.getByAddress("x", ll, 5).hashCode());
p("getByAddress(\"host\", 127.0.0.1 bytes).hashCode()", () -> InetAddress.getByAddress("host", new byte[]{127,0,0,1}).hashCode());
h("# == randomized verification (seed 20261228) ==");
Random r = new Random(20261228L); int bad = 0, n = 0, badU = 0;
for (int i = 0; i < 100000; i++) {
  byte[] b = new byte[r.nextBoolean() ? 4 : 16]; r.nextBytes(b);
  InetAddress a = InetAddress.getByAddress(b);
  n++; if (a.hashCode() != HB(a.getAddress())) { bad++; if (bad < 5) h("MISMATCH " + a); }
  if (b.length == 16 && a instanceof Inet6Address && a.hashCode() != HU(b)) badU++;
}
h("checked " + n + " values, mismatches HB " + bad + ", (16-byte values where unsigned variant HU differs: " + badU + ")");
/exit
