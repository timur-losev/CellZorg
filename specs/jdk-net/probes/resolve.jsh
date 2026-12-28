/open prelude.jsh
h("# java.net.preferIPv6Addresses=" + System.getProperty("java.net.preferIPv6Addresses") + " java.net.preferIPv4Stack=" + System.getProperty("java.net.preferIPv4Stack"));
h("# == getAllByName / getByName on literals and special names ==");
String[] s = { "127.0.0.1", "::1", "[::1]", "[127.0.0.1]", "::ffff:1.2.3.4", "[::ffff:1.2.3.4]", "fe80::1%1", "[fe80::1%1]", "fe80::1%99", "fe80::1%0", "fe80::1%-1", "fe80::1%abc", "fe80::1%loopback_0", "fe80::1%", "::1%1", "1.2.3.4%1",
  "localhost", "LOCALHOST", "localhost.", "", null, "1.2.3.256", "256.1.1.1", "[::1", "::1]", "[]", "[", "]", ":::", "1::2::3", "::g", "12345::", "1.2.3", "1.2", "1", "0x7f.1", "017.0.0.1", "127.1", "2130706433", "1.2.3.4.5", "01.02.03.04", "1.2.3.-1", " 127.0.0.1", "127.0.0.1 ", "::ffff:1.2.3.256", "[::1]:80", "0:0:0:0:0:0:0:1:2", "::1.2.3.4", "1:2:3:4:5:6:1.2.3.4", "fe80::1%eth0" };
for (String t : s) {
  String q = t == null ? "null" : "\"" + t + "\"";
  p("getAllByName(" + q + ")", () -> InetAddress.getAllByName(t));
}
p("getByName(\"\")", () -> InetAddress.getByName(""));
p("getByName(null)", () -> InetAddress.getByName(null));
p("getLoopbackAddress()", () -> InetAddress.getLoopbackAddress());
h("# == toString / getHostAddress / getHostName / getCanonicalHostName (literal-built) ==");
String[] u = { "127.0.0.1", "::1", "::", "fe80::1%1", "[fe80::1%1]", "2001:db8::ff00:42:8329", "2001:0DB8:0000:0000:0000:0000:0000:0001", "::ffff:1.2.3.4", "::1.2.3.4", "0.0.0.0" };
for (String t : u) p(t, () -> { InetAddress a = A(t); return "toString=" + a + " | getHostAddress=" + a.getHostAddress(); });
p("getByAddress(\"myhost\", 127.0.0.1)", () -> { InetAddress a = InetAddress.getByAddress("myhost", new byte[]{127,0,0,1}); return "toString=" + a + " | getHostAddress=" + a.getHostAddress() + " | getHostName=" + a.getHostName(); });
p("getByAddress(\"myhost\", ::1 bytes)", () -> { InetAddress a = InetAddress.getByAddress("myhost", A("::1").getAddress()); return "toString=" + a + " | getHostAddress=" + a.getHostAddress(); });
p("Inet6Address.getByAddress(\"h6\", fe80::1, 7)", () -> { InetAddress a = Inet6Address.getByAddress("h6", A("fe80::1").getAddress(), 7); return "toString=" + a + " | getHostAddress=" + a.getHostAddress(); });
p("getByAddress(\"\", 127.0.0.1)", () -> { InetAddress a = InetAddress.getByAddress("", new byte[]{127,0,0,1}); return "toString=" + a + " | getHostAddress=" + a.getHostAddress(); });
p("localhost entries", () -> { StringBuilder sb = new StringBuilder(); for (InetAddress a : InetAddress.getAllByName("localhost")) sb.append("toString=" + a + " getHostAddress=" + a.getHostAddress() + " ; "); return sb.toString(); });
p("getLoopbackAddress toString", () -> InetAddress.getLoopbackAddress().toString());
p("Arrays.toString(getAllByName(\"localhost\"))", () -> Arrays.toString(InetAddress.getAllByName("localhost")));
p("Arrays.toString([127.0.0.1, ::1])", () -> Arrays.toString(new InetAddress[]{A("127.0.0.1"), A("::1")}));
p("List.of(127.0.0.1, ::1).toString()", () -> List.of(A("127.0.0.1"), A("::1")).toString());
p("Arrays.toString(new InetAddress[0])", () -> Arrays.toString(new InetAddress[0]));
p("literal 127.0.0.1 getHostName (reverse lookup, OS-dependent)", () -> A("127.0.0.1").getHostName());
p("literal 127.0.0.1 toString after getHostName", () -> { InetAddress a = A("127.0.0.1"); a.getHostName(); return a.toString(); });
h("# == InetSocketAddress ==");
p("new ISA(\"127.0.0.1\", 9200)", () -> { InetSocketAddress x = new InetSocketAddress("127.0.0.1", 9200); return "getHostString=" + x.getHostString() + " | toString=" + x + " | getAddress=" + x.getAddress() + " | unresolved=" + x.isUnresolved(); });
p("new ISA(\"::1\", 9200)", () -> { InetSocketAddress x = new InetSocketAddress("::1", 9200); return "getHostString=" + x.getHostString() + " | toString=" + x + " | getAddress=" + x.getAddress(); });
p("new ISA(\"[::1]\", 9200)", () -> { InetSocketAddress x = new InetSocketAddress("[::1]", 9200); return "getHostString=" + x.getHostString() + " | toString=" + x + " | unresolved=" + x.isUnresolved(); });
p("new ISA(\"fe80::1%1\", 9200)", () -> { InetSocketAddress x = new InetSocketAddress("fe80::1%1", 9200); return "getHostString=" + x.getHostString() + " | toString=" + x; });
p("new ISA(\"localhost\", 9200)", () -> { InetSocketAddress x = new InetSocketAddress("localhost", 9200); return "getHostString=" + x.getHostString() + " | toString=" + x + " | getAddress=" + x.getAddress(); });
p("new ISA(A(\"127.0.0.1\"), 9200)", () -> { InetSocketAddress x = new InetSocketAddress(A("127.0.0.1"), 9200); return "getHostString=" + x.getHostString() + " | toString=" + x; });
p("new ISA(A(\"::1\"), 9200)", () -> { InetSocketAddress x = new InetSocketAddress(A("::1"), 9200); return "getHostString=" + x.getHostString() + " | toString=" + x; });
p("new ISA(A(\"localhost\"), 9200)", () -> { InetSocketAddress x = new InetSocketAddress(A("localhost"), 9200); return "getHostString=" + x.getHostString() + " | toString=" + x; });
p("new ISA(getByAddress(\"myhost\",127.0.0.1), 9200)", () -> { InetSocketAddress x = new InetSocketAddress(InetAddress.getByAddress("myhost", new byte[]{127,0,0,1}), 9200); return "getHostString=" + x.getHostString() + " | toString=" + x; });
p("ISA.createUnresolved(\"::1\", 9200)", () -> { InetSocketAddress x = InetSocketAddress.createUnresolved("::1", 9200); return "getHostString=" + x.getHostString() + " | toString=" + x; });
p("ISA.createUnresolved(\"example.invalid\", 9200)", () -> { InetSocketAddress x = InetSocketAddress.createUnresolved("example.invalid", 9200); return "getHostString=" + x.getHostString() + " | toString=" + x; });
p("new ISA(\"no-such-host.invalid\", 9200)", () -> { InetSocketAddress x = new InetSocketAddress("no-such-host.invalid", 9200); return "getHostString=" + x.getHostString() + " | toString=" + x + " | unresolved=" + x.isUnresolved(); });
p("new ISA(9200)", () -> { InetSocketAddress x = new InetSocketAddress(9200); return "getHostString=" + x.getHostString() + " | toString=" + x; });
p("new ISA((InetAddress)null, 9200)", () -> { InetSocketAddress x = new InetSocketAddress((InetAddress) null, 9200); return "getHostString=" + x.getHostString() + " | toString=" + x; });
p("getAllByName(\"no-such-host.invalid\")", () -> InetAddress.getAllByName("no-such-host.invalid"));
h("# == String.substring ==");
p("\"_\".substring(1, 0)", () -> "_".substring(1, 0));
p("\"_\".substring(2)", () -> "_".substring(2));
p("\"_\".substring(-1)", () -> "_".substring(-1));
p("\"abc\".substring(2, 1)", () -> "abc".substring(2, 1));
p("\"abc\".substring(0, 4)", () -> "abc".substring(0, 4));
p("\"abc\".substring(-1, 2)", () -> "abc".substring(-1, 2));
p("\"_\".substring(1, 1)", () -> "_".substring(1, 1));
p("\"\".substring(1, 0)", () -> "".substring(1, 0));
/exit
