/open prelude.jsh
for (String t : new String[]{"2001:db8::1%1", "2001:db8::1%0", "[2001:db8::1%1]", "fec0::1%1", "ff02::1%1", "::ffff:1.2.3.4%1", "127.0.257", "007.008.009.010", "02130706689", "0:0:0:0:0:ffff:1.2.3.4", "::FFFF:1.2.3.4", "::ffff:1.2.3", "1080::8:800:200C:417A", "[1080:0:0:0:8:800:200C:417A]", "::1%loopback_0", "::1%2147483647", "::1%2147483648", "fe80::1%+1", "fe80::1%01", "fe80::1%1%2", "1:2:3:4:5:6:7::", "::2:3:4:5:6:7:8", "1:2:3:4:5:6:7:8::", "0001:2:3:4:5:6:7:8", "00001:2:3:4:5:6:7:8"})
  p("getByName(\"" + t + "\")", () -> InetAddress.getByName(t));
p("::1%loopback_0 equals ::1 / hash", () -> A("::1%loopback_0").equals(A("::1")) + " " + A("::1%loopback_0").hashCode());
p("::1%loopback_0 getScopeId / getScopedInterface", () -> ((Inet6Address) A("::1%loopback_0")).getScopeId() + " " + ((Inet6Address) A("::1%loopback_0")).getScopedInterface());
p("Inet4Address.ofLiteral(\"1.2.3.256\")", () -> Inet4Address.ofLiteral("1.2.3.256"));
p("Inet4Address.ofLiteral(\"0x7f.1\")", () -> Inet4Address.ofLiteral("0x7f.1"));
p("Inet6Address.ofLiteral(\"[::1\")", () -> Inet6Address.ofLiteral("[::1"));
p("InetAddress.ofLiteral(\"::ffff:1.2.3.4\")", () -> InetAddress.ofLiteral("::ffff:1.2.3.4"));
p("InetAddress.ofLiteral(\"localhost\")", () -> InetAddress.ofLiteral("localhost"));
p("Boolean.getBoolean semantics check: Boolean.parseBoolean(\"TRUE\")", () -> Boolean.parseBoolean("TRUE"));
/exit
