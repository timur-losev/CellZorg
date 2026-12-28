/open prelude.jsh
h("# == equals / hashCode pairs ==");
String[][] pairs = { {"127.0.0.1","::ffff:127.0.0.1"}, {"1.2.3.4","::ffff:1.2.3.4"}, {"1.2.3.4","::1.2.3.4"}, {"fe80::1","fe80::1%1"}, {"fe80::1%1","fe80::1%2"}, {"fe80::1%1","fe80::1%1"},
  {"::1","0:0:0:0:0:0:0:1"}, {"::1","[::1]"}, {"127.0.0.1","::1"}, {"0.0.0.0","::"}, {"2001:db8::1","2001:DB8:0::1"} };
for (String[] q : pairs) p(q[0] + " equals " + q[1], () -> { InetAddress a = A(q[0]), b = A(q[1]); return a.equals(b) + " / " + b.equals(a) + " hash " + a.hashCode() + " " + b.hashCode(); });
byte[] ll = A("fe80::1").getAddress();
p("getByAddress(null,fe80::1,3) equals getByAddress(null,fe80::1,4)", () -> Inet6Address.getByAddress(null, ll, 3).equals(Inet6Address.getByAddress(null, ll, 4)));
p("getByAddress(null,fe80::1,3) equals fe80::1", () -> Inet6Address.getByAddress(null, ll, 3).equals(A("fe80::1")));
p("getByAddress(\"a\",127.0.0.1) equals getByAddress(\"b\",127.0.0.1)", () -> InetAddress.getByAddress("a", new byte[]{127,0,0,1}).equals(InetAddress.getByAddress("b", new byte[]{127,0,0,1})));
p("getByAddress(16-byte ::ffff:1.2.3.4) class", () -> InetAddress.getByAddress(new byte[]{0,0,0,0,0,0,0,0,0,0,(byte)0xff,(byte)0xff,1,2,3,4}));
p("Inet6Address.getByAddress(null, 16-byte ::ffff:1.2.3.4, -1)", () -> Inet6Address.getByAddress(null, new byte[]{0,0,0,0,0,0,0,0,0,0,(byte)0xff,(byte)0xff,1,2,3,4}, -1));
p("Inet6Address.getByAddress(null, ::ffff:1.2.3.4, -1) equals 1.2.3.4", () -> Inet6Address.getByAddress(null, new byte[]{0,0,0,0,0,0,0,0,0,0,(byte)0xff,(byte)0xff,1,2,3,4}, -1).equals(A("1.2.3.4")));
p("Inet6Address.getByAddress(null, ::ffff:1.2.3.4, -1).hashCode()", () -> Inet6Address.getByAddress(null, new byte[]{0,0,0,0,0,0,0,0,0,0,(byte)0xff,(byte)0xff,1,2,3,4}, -1).hashCode());
p("Inet6Address.getByAddress(null, ::ffff:1.2.3.4, -1).isIPv4CompatibleAddress()", () -> ((Inet6Address)Inet6Address.getByAddress(null, new byte[]{0,0,0,0,0,0,0,0,0,0,(byte)0xff,(byte)0xff,1,2,3,4}, -1)).isIPv4CompatibleAddress());
p("getByAddress(5 bytes)", () -> InetAddress.getByAddress(new byte[5]));
p("getByAddress(null)", () -> InetAddress.getByAddress((byte[]) null));
p("Inet6Address.getByAddress(null, 4 bytes, 0)", () -> Inet6Address.getByAddress(null, new byte[4], 0));
p("Inet6Address.getByAddress(null, fe80::1, -1)", () -> Inet6Address.getByAddress(null, ll, -1));
p("Inet6Address.getByAddress(null, fe80::1, -1).getScopeId()", () -> ((Inet6Address)Inet6Address.getByAddress(null, ll, -1)).getScopeId());
p("::1.2.3.4 isIPv4CompatibleAddress", () -> ((Inet6Address)A("::1.2.3.4")).isIPv4CompatibleAddress());
h("# == HashSet<InetAddress> iteration order ==");
for (String[] q : new String[][] { {"127.0.0.1","::1"}, {"::1","127.0.0.1"} }) {
  p("HashSet insert " + Arrays.toString(q), () -> { Set<InetAddress> hs = new HashSet<>(); for (String t : q) hs.add(A(t)); return hs.toString(); });
  p("LinkedHashSet insert " + Arrays.toString(q), () -> { Set<InetAddress> hs = new LinkedHashSet<>(); for (String t : q) hs.add(A(t)); return hs.toString(); });
}
p("bucket(127.0.0.1) cap16", () -> { int x = A("127.0.0.1").hashCode(); return (x ^ (x >>> 16)) & 15; });
p("bucket(::1) cap16", () -> { int x = A("::1").hashCode(); return (x ^ (x >>> 16)) & 15; });
p("HashSet insert [127.0.0.1, ::1, 0.0.0.0, ::, fe80::1%1, fe80::1%2]", () -> { Set<InetAddress> hs = new HashSet<>(); for (String t : new String[]{"127.0.0.1","::1","0.0.0.0","::","fe80::1%1","fe80::1%2"}) hs.add(A(t)); return hs.toString(); });
p("HashSet insert [::ffff:127.0.0.1, 127.0.0.1] size", () -> { Set<InetAddress> hs = new HashSet<>(); hs.add(A("::ffff:127.0.0.1")); hs.add(A("127.0.0.1")); return hs.size() + " " + hs; });
h("# == predicates: anyLocal loopback linkLocal siteLocal multicast | MCGlobal MCNodeLocal MCLinkLocal MCSiteLocal MCOrgLocal ==");
String[] s = { "0.0.0.0", "::", "127.0.0.1", "127.0.0.2", "127.255.255.255", "126.255.255.255", "128.0.0.1", "::1", "::2", "::ffff:127.0.0.1", "::127.0.0.1", "::ffff:0.0.0.0",
  "169.254.0.0", "169.254.255.255", "169.253.255.255", "169.255.0.0", "fe80::", "fe80::1%1", "febf:ffff::", "fec0::", "fec0::1", "feff::1", "fe7f::1", "fc00::1", "fd00::1",
  "10.0.0.0", "10.255.255.255", "11.0.0.0", "9.255.255.255", "172.16.0.0", "172.31.255.255", "172.15.255.255", "172.32.0.0", "192.168.0.0", "192.168.255.255", "192.167.255.255", "192.169.0.0",
  "100.64.0.1", "224.0.0.0", "224.0.0.1", "224.0.1.1", "239.255.255.255", "239.192.0.1", "238.0.0.1", "240.0.0.0", "223.255.255.255", "255.255.255.255",
  "ff00::", "ff01::1", "ff02::1", "ff05::1", "ff08::1", "ff0e::1", "ff0f::1", "ff11::1", "ff12::1", "ff15::1", "ff18::1", "ff1e::1", "feff:ffff::", "2001:db8::1", "::ffff:224.0.0.1", "::ffff:10.0.0.1", "::ffff:169.254.1.1" };
for (String t : s) p(t, () -> { InetAddress a = A(t); return String.format("%-12s %s %s %s %s %s | %s %s %s %s %s", a.getClass().getSimpleName(),
  b(a.isAnyLocalAddress()), b(a.isLoopbackAddress()), b(a.isLinkLocalAddress()), b(a.isSiteLocalAddress()), b(a.isMulticastAddress()),
  b(a.isMCGlobal()), b(a.isMCNodeLocal()), b(a.isMCLinkLocal()), b(a.isMCSiteLocal()), b(a.isMCOrgLocal())); });
/exit
